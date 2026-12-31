use directories::{ProjectDirs, UserDirs};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::{Duration, Instant};
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, State, Theme as WindowTheme,
    WindowEvent,
};
use tracing::{info, warn};
use unisync_core::{
    apply_verified_update, check_sparkle_appcast, classify_smart_lens, detect_entities,
    download_and_verify_update, pinned_sparkle_public_key, test_imap_connection,
    ClipKindFilter, ClipboardDownloadPolicy, ClipboardDownloadPolicyState, ClipboardProbe,
    DiscoveredPeer, EngineConfig, HistoryCursor, ImapTestResult, ItemSpaceInfo,
    OtpCaptureInput, OtpConfig, PrivacyPolicyConfig, ShelfSearchFilter, SortOrder,
    TransferDirection, TransferSnapshot, TransferStatus, UniSyncEngine, UpdateTarget,
    DEFAULT_PIN_PAIRING_TTL_SECS, DEFAULT_QR_PAIRING_TTL_SECS, DEFAULT_SPARKLE_FEED_URL,
};
use unisync_mcp::{load_or_create_mcp_token, spawn_http_mcp_server, McpHandler, RunningMcpHttp};
use unisync_plugins::{PluginAction, PluginError, PluginHost, PluginInput};
use unisync_presence::{
    assemble_presence, format_socket, DiagnosticsView, DiscoveredView, MemberView, PeerPresence,
};
use unisync_protocol::{
    ColorInfo, DetectedEntity, DeviceId, DeviceProfile, HlcTimestamp, OtpInfo, PairingMode,
    PasteRecord, PasteRepresentation, PasteType, PlatformKind, SmartLens, SpaceId,
};
use uuid::Uuid;

mod clip_send;
mod event_pump;
mod file_actions;
mod hotkeys;
mod image_preview;
mod image_viewer_tools;
mod manual_capture;
mod native_security;
mod otp_bridge;
mod overlay_windows;
mod paste_stack;
mod positioning;
mod remote_host;
mod v5_commands;

const TRAY_ID: &str = "unisync-tray";
const STAGING_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const STAGING_GC_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
const CHANGED_DEBOUNCE: Duration = Duration::from_millis(100);
const TRANSFER_PROGRESS_THROTTLE: Duration = Duration::from_millis(120);
const OTP_PASTE_GRACE_PERIOD: Duration = Duration::from_millis(350);
const OVERLAY_IPC_FILE_NAME: &str = "overlay-ipc.json";
const MAX_OVERLAY_IPC_LINE_BYTES: usize = 256;

pub(crate) fn lock_unpoisoned<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn read_unpoisoned<T>(rw: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    rw.read().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn write_unpoisoned<T>(rw: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    rw.write().unwrap_or_else(|e| e.into_inner())
}

#[cfg(windows)]
use unisync_platform_windows::{
    clear_otp_item_if_matches, clipboard::write_needs_blob_preparation,
    disable_process_power_throttling, notification_access_status,
    request_notification_access as win_request_notification_access,
    set_autostart as platform_set_autostart, write_otp_item_to_clipboard, NotificationStatusReport,
    PlatformError, WindowsClipboardService, WindowsNotificationWatcher,
};

#[cfg(target_os = "macos")]
use unisync_platform_macos::{
    check_messages_access, check_native_sparkle_updates,
    clear_otp_item_if_matches as mac_clear_otp_item_if_matches, is_native_sparkle_available,
    set_autostart as mac_set_autostart, start_native_sparkle,
    write_otp_item_to_pasteboard as mac_write_otp_item_to_pasteboard,
    write_record_plain_text_to_pasteboard as mac_write_record_plain_text,
    write_record_to_pasteboard_with_staging as mac_write_record_with_staging,
    BackgroundActivityGuard, MacosClipboardService, MessagesAccessStatus, MessagesOtpWatcher,
};

#[cfg(target_os = "linux")]
use unisync_platform_linux::{
    is_wayland_exclusion_limited, open_path_in_os as linux_open_path,
    open_url_in_os as linux_open_url, set_autostart as linux_set_autostart, LinuxClipboardService,
};

#[cfg(windows)]
async fn await_windows_clipboard_write(
    completion: tokio::sync::oneshot::Receiver<Result<(), PlatformError>>,
    queued: Option<tokio::sync::oneshot::Receiver<tokio::time::Instant>>,
) -> Result<(), String> {
    let timeout = Duration::from_secs(2);
    let deadline = match queued {
        Some(queued) => queued.await.ok().map(|queued_at| queued_at + timeout),
        None => Some(tokio::time::Instant::now() + timeout),
    };
    let result = if let Some(deadline) = deadline {
        tokio::time::timeout_at(deadline, completion)
            .await
            .map_err(|_| {
                "The clipboard did not respond. Try again when it is available.".to_string()
            })?
    } else {
        // A failed preparation delivers its error and drops the queue signal.
        completion.await
    };
    result
        .map_err(|_| "The Windows clipboard service stopped".to_string())?
        .map_err(|err| err.to_string())
}

fn default_true() -> bool {
    true
}

fn default_feed_url() -> String {
    DEFAULT_SPARKLE_FEED_URL.to_string()
}

fn default_media_ttl_days() -> u32 {
    7
}

fn default_max_storage_mb() -> u32 {
    2048
}

fn default_download_dir(data_dir: &Path) -> PathBuf {
    UserDirs::new()
        .and_then(|u| u.download_dir().map(|d| d.join("UniSync")))
        .unwrap_or_else(|| data_dir.join("received-files"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Theme {
    #[default]
    System,
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Accent {
    #[default]
    Indigo,
    Teal,
    Sky,
    Violet,
    Emerald,
    Amber,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Density {
    #[default]
    Comfortable,
    Compact,
}

fn deserialize_lossy_or_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    match serde_json::from_value::<T>(value) {
        Ok(parsed) => Ok(parsed),
        Err(err) => {
            warn!("ignoring invalid appearance preference value ({err}); falling back to default");
            Ok(T::default())
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
struct Appearance {
    #[serde(deserialize_with = "deserialize_lossy_or_default")]
    theme: Theme,
    #[serde(deserialize_with = "deserialize_lossy_or_default")]
    accent: Accent,
    #[serde(deserialize_with = "deserialize_lossy_or_default")]
    density: Density,
}

mod paste_target;
mod relay_credentials;
mod startup;

#[cfg(test)]
fn parse_desktop_prefs(raw: &str) -> DesktopPrefs {
    match serde_json::from_str(raw) {
        Ok(prefs) => prefs,
        Err(err) => {
            warn!("failed parsing desktop_prefs.json ({err}); falling back to defaults");
            DesktopPrefs::default()
        }
    }
}

struct SettingsRecovery {
    backup_path: PathBuf,
    new_backup: bool,
}

fn load_desktop_prefs(data_dir: &Path) -> Result<(DesktopPrefs, Option<SettingsRecovery>), String> {
    let path = data_dir.join("desktop_prefs.json");
    let raw = match std::fs::read(&path) {
        Ok(raw) => raw,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok((DesktopPrefs::default(), None));
        }
        Err(err) => return Err(format!("Unable to read desktop settings: {err}")),
    };
    if let Ok(prefs) = serde_json::from_slice(&raw) {
        return Ok((prefs, None));
    }

    let prior_backup = std::fs::read_dir(data_dir)
        .map_err(|err| format!("Unable to inspect the desktop settings backups: {err}"))?
        .filter_map(Result::ok)
        .filter(|entry| {
            entry.file_type().is_ok_and(|kind| kind.is_file())
                && entry.file_name().to_str().is_some_and(|name| {
                    name.starts_with("desktop_prefs.bad-") && name.ends_with(".json")
                })
        })
        .map(|entry| entry.path())
        .find(|path| std::fs::read(path).is_ok_and(|bytes| bytes == raw));
    let new_backup = prior_backup.is_none();
    let backup_path = match prior_backup {
        Some(path) => path,
        None => {
            let path = data_dir.join(format!("desktop_prefs.bad-{}.json", Uuid::now_v7()));
            write_prefs_file(&path, &raw)
                .map_err(|err| format!("Unable to back up the damaged desktop settings: {err}"))?;
            path
        }
    };
    let mut recovered: DesktopPrefs = std::fs::read(data_dir.join("desktop_prefs.json.bak"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    recovered.capture_enabled = false;
    recovered.automatic_clipboard_sync = false;
    recovered.wayland_capture_unknown_source = false;
    Ok((recovered, Some(SettingsRecovery { backup_path, new_backup })))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct DesktopPrefs {
    pub(crate) hotkey: String,
    #[serde(default)]
    pub(crate) hotkeys: Option<hotkeys::HotkeyPrefs>,
    pub(crate) local_only_delete: bool,
    pub(crate) autostart: bool,
    pub(crate) capture_enabled: bool,
    pub(crate) automatic_clipboard_sync: bool,
    pub(crate) wayland_capture_unknown_source: bool,
    pub(crate) excluded_apps: Vec<String>,
    pub(crate) relay_url: Option<String>,
    pub(crate) relay_token: Option<String>,
    #[serde(default)]
    relay_credential: Option<Uuid>,
    #[serde(default)]
    pub(crate) setup_completed: bool,
    #[serde(default)]
    pub(crate) device_name: Option<String>,
    #[serde(default)]
    pub(crate) url_previews_enabled: bool,
    #[serde(default = "default_true")]
    pub(crate) incoming_sync_toasts: bool,
    #[serde(default = "default_true")]
    pub(crate) auto_accept_files: bool,
    #[serde(default)]
    pub(crate) download_dir: Option<String>,
    #[serde(default = "default_media_ttl_days")]
    pub(crate) media_ttl_days: u32,
    #[serde(default = "default_max_storage_mb")]
    pub(crate) max_storage_mb: u32,
    #[serde(default = "default_true")]
    pub(crate) auto_check_updates: bool,
    #[serde(default = "default_feed_url")]
    pub(crate) sparkle_feed_url: String,
    #[serde(default)]
    pub(crate) mcp_enabled: bool,
    #[serde(flatten)]
    appearance: Appearance,
    #[serde(default = "default_true")]
    pub(crate) remote_arrivals: bool,
    #[serde(default)]
    pub(crate) native_host_extension_ids: Vec<String>,
}

impl DesktopPrefs {
    pub(crate) fn effective_hotkeys(&self) -> hotkeys::HotkeyPrefs {
        hotkeys::migrate_from_legacy_hotkey(&self.hotkey, self.hotkeys.clone())
    }
}

impl Default for DesktopPrefs {
    fn default() -> Self {
        let default_hotkeys = hotkeys::HotkeyPrefs::default();
        Self {
            hotkey: default_hotkeys.legacy_hotkey(),
            hotkeys: Some(default_hotkeys),
            local_only_delete: false,
            autostart: false,
            capture_enabled: true,
            automatic_clipboard_sync: true,
            wayland_capture_unknown_source: false,
            excluded_apps: Vec::new(),
            relay_url: None,
            relay_token: None,
            relay_credential: None,
            setup_completed: false,
            device_name: None,
            url_previews_enabled: false,
            incoming_sync_toasts: true,
            auto_accept_files: false,
            download_dir: None,
            media_ttl_days: default_media_ttl_days(),
            max_storage_mb: default_max_storage_mb(),
            auto_check_updates: true,
            sparkle_feed_url: default_feed_url(),
            mcp_enabled: false,
            appearance: Appearance::default(),
            remote_arrivals: true,
            native_host_extension_ids: Vec::new(),
        }
    }
}

fn detect_os_device_name() -> String {
    #[cfg(target_os = "macos")]
    {
        for key in ["ComputerName", "LocalHostName"] {
            if let Ok(out) = std::process::Command::new("scutil")
                .args(["--get", key])
                .output()
            {
                if out.status.success() {
                    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    if !s.is_empty() {
                        return s;
                    }
                }
            }
        }
        std::env::var("HOSTNAME").unwrap_or_else(|_| "UniSync Mac".to_string())
    }
    #[cfg(windows)]
    {
        std::env::var("COMPUTERNAME")
            .or_else(|_| std::env::var("HOSTNAME"))
            .unwrap_or_else(|_| "UniSync PC".to_string())
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        std::env::var("HOSTNAME")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                std::fs::read_to_string("/etc/hostname")
                    .ok()
                    .map(|s| s.trim().to_string())
            })
            .unwrap_or_else(|| "UniSync Desktop".to_string())
    }
}

fn native_sparkle_active() -> bool {
    #[cfg(target_os = "macos")]
    {
        is_native_sparkle_available()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

fn sparkle_backend_label() -> String {
    if cfg!(target_os = "macos") {
        "Automatic updates (macOS)".to_string()
    } else if cfg!(windows) {
        "Automatic updates (Windows)".to_string()
    } else {
        "Automatic updates (Linux)".to_string()
    }
}

fn effective_update_feed_url(override_url: Option<String>) -> String {
    if let Ok(env_url) = std::env::var("UNISYNC_UPDATE_FEED_URL") {
        let trimmed = env_url.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    override_url
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(default_feed_url)
}

// -----------------------------------------------------------------------------
// DTOs
// -----------------------------------------------------------------------------

use v5_commands::dtos::{DeviceSpaceRoleDto, FileEntryDto, SpaceIdDto};

#[derive(Debug, Clone, Serialize)]
pub(crate) struct PasteItemDto {
    review_version: String,
    id: String,
    origin_device_id: String,
    origin_device_name: String,
    created_ms: u64,
    updated_ms: u64,
    updated_logical: u32,
    copied_ms: u64,
    copied_logical: u32,
    primary_type: String,
    preview_text: String,
    html_content: Option<String>,
    rich_source: Option<String>,
    source_app_id: Option<String>,
    source_app_name: Option<String>,
    is_code_snippet: bool,
    code_language: Option<String>,
    color_info: Option<ColorInfo>,
    is_pinned: bool,
    tags: Vec<String>,
    ocr_text: Option<String>,
    url_title: Option<String>,
    total_size_bytes: u64,
    file_name: Option<String>,
    file_entries: Vec<FileEntryDto>,
    manifest_spilled: bool,
    thumbnail_data_url: Option<String>,
    image_width: Option<u32>,
    image_height: Option<u32>,
    mime_type: Option<String>,
    blob_cached_locally: bool,
    kept_offline: bool,
    acked_peer_ids: Vec<String>,
    gated_peer_ids: Vec<String>,
    otp_info: Option<OtpInfo>,
    expires_at_ms: Option<u64>,
    smart_lens: String,
    detected_entities: Vec<DetectedEntity>,
    space_id: SpaceIdDto,
    is_bridged: bool,
    bridged_expires_at_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ocr_status: Option<&'static str>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct HistoryPageDto {
    items: Vec<PasteItemDto>,
    next_cursor: Option<String>,
    has_more: bool,
    total_count: Option<usize>,
}

#[derive(Debug, Clone, Serialize)]
struct OtpArrivalEventDto {
    item: PasteItemDto,
    origin_device_name: String,
    auto_copied: bool,
    mask_by_default: bool,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct OtpExpiredEventDto {
    pub(crate) item_id: String,
    pub(crate) is_otp: bool,
}

#[derive(Debug, Clone, Serialize)]
struct OtpCaptureStatusDto {
    platform: String,
    notification_access: String,
    notification_watcher_running: bool,
    notification_detail: String,
    imap_running: bool,
    imap_summary: otp_bridge::ImapOtpSummaryDto,
    owner_ipc_running: bool,
    native_host_registered: bool,
    native_host_browsers: Vec<String>,
    native_host_binary: Option<String>,
    native_host_extension_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
struct PeerDto {
    device_id: String,
    device_name: String,
    platform: String,
    is_self: bool,
    connected: bool,
    transport_tier: Option<String>,
    iroh_node_id: Option<String>,
    endpoints: Vec<String>,
    seen_on_lan: bool,
    last_seen_ms: Option<u64>,
    last_connected_ms: Option<u64>,
    last_error: Option<String>,
    next_retry_ms: Option<u64>,
    direct_lookup_ready: bool,
    direct_close_reason: Option<String>,
    iroh_lookup_ready: bool,
    iroh_close_reason: Option<String>,
    space_role: DeviceSpaceRoleDto,
    color_slot: u8,
    latency_ms: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
struct DiscoveredPeerDto {
    device_id: String,
    device_name: String,
    platform: String,
    addr: String,
    iroh_node_id: Option<String>,
    supports_nearby_pairing: bool,
}

#[derive(Debug, Clone, Serialize)]
struct PairingOfferDto {
    mode: String,
    pin6: Option<String>,
    qr_uri: Option<String>,
    expires_at_ms: u64,
    listen_addr: String,
}

#[derive(Debug, Clone, Serialize)]
struct TransferFileEntryDto {
    file_index: u32,
    relative_path: String,
    size_bytes: u64,
    is_dir: bool,
}

#[derive(Debug, Clone, Serialize)]
struct FileTransferDto {
    transfer_id: String,
    direction: TransferDirection,
    peer_device_id: String,
    peer_device_name: String,
    entries: Vec<TransferFileEntryDto>,
    total_files: u32,
    completed_files: u32,
    total_bytes: u64,
    transferred_bytes: u64,
    bytes_per_sec: u64,
    eta_secs: Option<u64>,
    current_file: Option<String>,
    status: TransferStatus,
    note: Option<String>,
    save_dir: Option<String>,
    saved_paths: Vec<String>,
    error: Option<String>,
    created_at_ms: u64,
    updated_at_ms: u64,
}

impl From<&TransferSnapshot> for FileTransferDto {
    fn from(s: &TransferSnapshot) -> Self {
        Self {
            transfer_id: s.transfer_id.to_string(),
            direction: s.direction,
            peer_device_id: s.peer_device_id.to_hex(),
            peer_device_name: s.peer_device_name.clone(),
            entries: s
                .entries
                .iter()
                .map(|e| TransferFileEntryDto {
                    file_index: e.file_index,
                    relative_path: e.relative_path.clone(),
                    size_bytes: e.size_bytes,
                    is_dir: e.is_dir,
                })
                .collect(),
            total_files: s.total_files,
            completed_files: s.completed_files,
            total_bytes: s.total_bytes,
            transferred_bytes: s.transferred_bytes,
            bytes_per_sec: s.bytes_per_sec,
            eta_secs: s.eta_secs,
            current_file: s.current_file.clone(),
            status: s.status,
            note: s.note.clone(),
            save_dir: s.save_dir.as_ref().map(|p| p.to_string_lossy().to_string()),
            saved_paths: s
                .saved_paths
                .iter()
                .map(|p| p.to_string_lossy().to_string())
                .collect(),
            error: s.error.clone(),
            created_at_ms: s.created_at_ms,
            updated_at_ms: s.updated_at_ms,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
struct UpdateCheckDto {
    current_version: String,
    latest_version: String,
    update_available: bool,
    feed_url: String,
    backend: String,
    native_sparkle_active: bool,
    signature_verification_ready: bool,
    release_notes: Option<String>,
    pub_date: Option<String>,
    download_url: Option<String>,
    download_size_bytes: Option<u64>,
    ed_signature: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct UpdateProgressDto {
    downloaded_bytes: u64,
    total_bytes: u64,
    stage: String,
}

#[derive(Debug, Clone, Serialize)]
struct PluginDto {
    id: String,
    name: String,
    version: String,
    description: String,
    supported_types: Vec<String>,
    approved: bool,
    needs_reapproval: bool,
}

#[derive(Debug, Clone, Serialize)]
struct StatusDto {
    device_id: String,
    device_name: String,
    platform: String,
    app_version: String,
    circle_id: String,
    circle_epoch: u64,
    quic_addr: String,
    iroh_node_id: Option<String>,
    capture_enabled: bool,
    automatic_clipboard_sync: bool,
    setup_completed: bool,
    hotkey: String,
    hotkeys: hotkeys::HotkeyPrefs,
    local_only_delete: bool,
    autostart: Option<bool>,
    url_previews_enabled: bool,
    incoming_sync_toasts: bool,
    auto_accept_files: bool,
    download_dir: String,
    media_ttl_days: u32,
    max_storage_mb: u32,
    sparkle_backend: String,
    native_sparkle_active: bool,
    sparkle_feed_url: String,
    auto_check_updates: bool,
    mcp_running: bool,
    mcp_addr: Option<String>,
    mcp_token: Option<String>,
    relay_url: Option<String>,
    relay_token_configured: bool,
    hotkey_registered: bool,
    wayland_exclusion_limited: bool,
    wayland_capture_unknown_source: bool,
    excluded_apps: Vec<String>,
    all_tags: Vec<String>,
    peers: Vec<PeerDto>,
    nearby_pairing: Option<unisync_core::NearbyPairingPrompt>,
    #[serde(flatten)]
    appearance: Appearance,
    capture_now_available: bool,
    native_clipboard: bool,
    paste_permission_granted: bool,
    remote_arrivals: bool,
    clipboard_download_policy: ClipboardDownloadPolicyState,
}

fn paste_permission_granted_now() -> bool {
    #[cfg(target_os = "macos")]
    {
        unisync_platform_macos::is_accessibility_trusted(false)
    }
    #[cfg(not(target_os = "macos"))]
    {
        true
    }
}

const fn tray_opens_menu_on_left_click() -> bool {
    cfg!(target_os = "macos")
}

#[derive(Clone, Serialize)]
struct ItemArrived {
    item_id: String,
    origin_device_name: String,
    primary_type: String,
    preview: String,
}

#[derive(Clone)]
pub(crate) struct TrayHandles {
    status_item: MenuItem<tauri::Wry>,
    capture_item: CheckMenuItem<tauri::Wry>,
    auto_sync_item: CheckMenuItem<tauri::Wry>,
}

enum OtpClipboardWork {
    IncomingOtp {
        item_id: Uuid,
        origin_device_name: String,
        allow_auto_copy: bool,
    },
    ClearExpired {
        item_id: Uuid,
        fallback_codes: Vec<String>,
    },
}

/// Live eligibility decision evaluated right before the OTP clipboard worker executes
/// [`OtpClipboardWork::IncomingOtp`] (so stale queued items never copy or announce after
/// OTP disable, auto-copy toggle, dismiss, consume, burn, or expiry).
#[derive(Debug, Clone)]
pub(crate) struct LiveOtpDeliveryDecision {
    pub record: PasteRecord,
    pub auto_copy: bool,
}

fn current_otp_settings(
    engine: &UniSyncEngine,
    dismissed: &Mutex<HashSet<Uuid>>,
    id: Uuid,
) -> Option<OtpConfig> {
    let config = engine.otp_config();
    (config.enabled && !lock_unpoisoned(dismissed).contains(&id)).then_some(config)
}

/// Evaluates whether `item_id` is still eligible to be announced (and optionally auto-copied)
/// against live [`OtpConfig`], live engine storage state, and session HUD dismissals.
pub(crate) fn evaluate_live_otp_delivery(
    engine: &UniSyncEngine,
    hud_dismissed_otp_ids: &Mutex<HashSet<Uuid>>,
    item_id: Uuid,
    allow_auto_copy: bool,
) -> Option<LiveOtpDeliveryDecision> {
    let live_record = load_live_manual_otp_record(engine, item_id).ok()?;
    // A database read can block long enough for settings or HUD visibility to change.
    let cfg = current_otp_settings(engine, hud_dismissed_otp_ids, item_id)?;
    Some(LiveOtpDeliveryDecision {
        record: live_record,
        auto_copy: allow_auto_copy && cfg.auto_copy_incoming,
    })
}

/// Outcome of processing a queued [`OtpClipboardWork::IncomingOtp`] item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum IncomingOtpWorkOutcome {
    SkippedIneligible,
    Delivered {
        item_id: Uuid,
        auto_copied: bool,
        mask_by_default: bool,
    },
}

/// Executes one queued incoming OTP item off the broadcast pump, re-reading live OTP config,
/// session HUD dismissals, and engine eligibility right before acquiring `paste_lock`, right
/// after acquiring `paste_lock` (before touching the OS clipboard), and again right before
/// emitting `"otp-arrival"` so queued items behind slow clipboard work never use stale config
/// or copy/announce an already-disabled, HUD-dismissed, consumed, burned, dismissed, or expired code.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn execute_incoming_otp_work<CopyFn, CopyFut, EmitFn>(
    engine: &Arc<UniSyncEngine>,
    hud_dismissed_otp_ids: &Arc<Mutex<HashSet<Uuid>>>,
    paste_lock: &tokio::sync::Mutex<()>,
    shutting_down: &AtomicBool,
    item_id: Uuid,
    origin_device_name: String,
    allow_auto_copy: bool,
    copy_to_clipboard: CopyFn,
    emit_arrival: EmitFn,
) -> IncomingOtpWorkOutcome
where
    CopyFn: FnOnce(PasteRecord) -> CopyFut,
    CopyFut: std::future::Future<Output = Result<(), String>>,
    EmitFn: FnOnce(OtpArrivalEventDto),
{
    if shutting_down.load(Ordering::Acquire) {
        return IncomingOtpWorkOutcome::SkippedIneligible;
    }

    let eng_check = Arc::clone(engine);
    let dismissed_check = Arc::clone(hud_dismissed_otp_ids);
    let initial = match tokio::task::spawn_blocking(move || {
        evaluate_live_otp_delivery(&eng_check, &dismissed_check, item_id, allow_auto_copy)
    })
    .await
    {
        Ok(Some(decision)) => decision,
        _ => return IncomingOtpWorkOutcome::SkippedIneligible,
    };

    let auto_copied = if initial.auto_copy {
        let _paste = paste_lock.lock().await;
        if shutting_down.load(Ordering::Acquire) {
            return IncomingOtpWorkOutcome::SkippedIneligible;
        }
        let eng_recheck = Arc::clone(engine);
        let dismissed_recheck = Arc::clone(hud_dismissed_otp_ids);
        let rechecked = match tokio::task::spawn_blocking(move || {
            evaluate_live_otp_delivery(&eng_recheck, &dismissed_recheck, item_id, allow_auto_copy)
        })
        .await
        {
            Ok(Some(decision)) => decision,
            _ => return IncomingOtpWorkOutcome::SkippedIneligible,
        };
        let Some(cfg) = current_otp_settings(engine, hud_dismissed_otp_ids, item_id) else {
            return IncomingOtpWorkOutcome::SkippedIneligible;
        };
        if rechecked.auto_copy && cfg.auto_copy_incoming && !shutting_down.load(Ordering::Acquire) {
            match copy_to_clipboard(rechecked.record).await {
                Ok(()) => true,
                Err(err) => {
                    warn!(
                        item_id = %item_id,
                        "failed auto-copying incoming OTP ephemerally: {err}"
                    );
                    false
                }
            }
        } else {
            false
        }
    } else {
        false
    };

    if shutting_down.load(Ordering::Acquire) {
        return IncomingOtpWorkOutcome::SkippedIneligible;
    }

    // Re-evaluate live config, HUD dismissals, and record eligibility right before emitting
    // `otp-arrival` so mutations occurring during `copy_to_clipboard` (or while `auto_copy` was
    // false) never emit a stale arrival payload or stale `mask_by_default`.
    let eng_dto = Arc::clone(engine);
    let dismissed_dto = Arc::clone(hud_dismissed_otp_ids);
    let dto = match tokio::task::spawn_blocking(move || {
        let fresh = evaluate_live_otp_delivery(&eng_dto, &dismissed_dto, item_id, allow_auto_copy)?;
        let space_info = eng_dto
            .get_item_space_info(fresh.record.id)
            .unwrap_or_default();
        Some(record_to_dto_for_engine(
            &eng_dto,
            &fresh.record,
            space_info,
        ))
    })
    .await
    {
        Ok(Some(dto)) => dto,
        _ => return IncomingOtpWorkOutcome::SkippedIneligible,
    };

    let Some(cfg) = current_otp_settings(engine, hud_dismissed_otp_ids, item_id) else {
        return IncomingOtpWorkOutcome::SkippedIneligible;
    };
    if shutting_down.load(Ordering::Acquire) {
        return IncomingOtpWorkOutcome::SkippedIneligible;
    }
    let mask_by_default = cfg.mask_by_default;
    emit_arrival(OtpArrivalEventDto {
        item: dto,
        origin_device_name,
        auto_copied,
        mask_by_default,
    });

    IncomingOtpWorkOutcome::Delivered {
        item_id,
        auto_copied,
        mask_by_default,
    }
}

pub(crate) struct AppState {
    pub(crate) engine: Arc<UniSyncEngine>,
    pub(crate) data_dir: PathBuf,
    /// Held until shutdown so the headless daemon cannot open the same database.
    data_owner: Mutex<Option<unisync_presence::DataDirGuard>>,
    /// Same authenticated CLI socket the headless daemon publishes.
    owner_ipc: Mutex<Option<unisync_cli::OwnerIpc>>,
    /// Authenticated loopback wake listener so second launches focus this tray instance.
    wake_listener: Mutex<Option<native_security::WakeListener>>,
    /// Authenticated loopback overlay trigger listener for Linux Wayland / CLI overlay actions
    /// (`stack`, `shelf`, `paste-next`, `show`, `toggle`, `send`, `circle`, `settings`).
    overlay_ipc: Mutex<Option<OverlayTriggerListener>>,
    /// Tracked background tasks aborted cleanly during shutdown.
    background_tasks: Mutex<Vec<tauri::async_runtime::JoinHandle<()>>>,
    /// Dynamic tray menu handles updated on peer/pause/auto-sync changes.
    tray_handles: Arc<Mutex<Option<TrayHandles>>>,
    /// Coalescing signal driving async tray tooltip/badge/status refreshes off the event pump.
    tray_refresh_notify: Arc<tokio::sync::Notify>,
    /// Coalescing signal driving off-main-thread Ambient HUD snapshot building + UI presentation.
    ambient_hud_notify: Arc<tokio::sync::Notify>,
    /// Lock-free coalescer scheduling `unisync://changed` visibility checks onto the main thread
    /// without blocking the engine event pump.
    changed_dispatch: Arc<event_pump::ChangedDispatchCoalescer>,
    /// Strictly FIFO worker channel for ephemeral OTP clipboard auto-copy and expiry auto-clear.
    otp_clipboard_tx: tokio::sync::mpsc::UnboundedSender<OtpClipboardWork>,
    pub(crate) prefs: Arc<RwLock<DesktopPrefs>>,
    pub(crate) prefs_writer: Arc<Mutex<()>>,
    pub(crate) paste_lock: tokio::sync::Mutex<()>,
    text_edit_lock: tokio::sync::Mutex<()>,
    plugin_host: PluginHost,
    mcp_server: Mutex<Option<RunningMcpHttp>>,
    mcp_running: Arc<AtomicBool>,
    pub(crate) shutting_down: Arc<AtomicBool>,
    quit_requested: AtomicBool,
    pub(crate) hotkey_registered: Arc<AtomicBool>,
    pub(crate) effective_os: Arc<Mutex<remote_host::EffectiveOsSettings>>,
    pub(crate) auto_sync: Arc<remote_host::AutoSyncCoordinator>,
    pending_ui_refresh: AtomicBool,
    update_install_lock: Arc<tokio::sync::Mutex<()>>,
    recent_local_downloads: Mutex<VecDeque<PathBuf>>,
    clip_send_staging: tokio::sync::RwLock<()>,
    local_path_selections: Mutex<HashSet<PathBuf>>,
    startup_notices: Mutex<Vec<String>>,
    last_external_paste_target: Mutex<Option<paste_target::PasteTarget>>,
    #[cfg(windows)]
    foreground_tracker: Mutex<Option<paste_target::ForegroundTracker>>,
    tracked_clipboard_otps: Mutex<otp_bridge::TrackedClipboardOtps>,
    /// Per-OTP paste grace deadlines (`Instant::now() + 350ms`) recorded inside `paste_lock` so
    /// immediate burn/delete/expiry events defer clipboard clearing until the target app finishes
    /// reading the pasted verification code.
    otp_paste_grace_until: Arc<Mutex<HashMap<Uuid, Instant>>>,
    /// Active OTP IDs locally dismissed from the Ambient HUD popup (via `hide_otp_pill`) without
    /// deleting them from history or hiding other Ambient HUD satellites (Paste Stack / Team Blades).
    hud_dismissed_otp_ids: Arc<Mutex<HashSet<Uuid>>>,
    team_offer_batch: event_pump::TeamOfferBatch,
    imap_running: AtomicBool,
    imap_last_error: Mutex<Option<String>>,
    pub(crate) overlays: overlay_windows::OverlayRuntimeState,
    #[cfg(windows)]
    clipboard: Mutex<Option<WindowsClipboardService>>,
    #[cfg(windows)]
    notification_watcher: Mutex<Option<WindowsNotificationWatcher>>,
    #[cfg(windows)]
    notification_status: Mutex<NotificationStatusReport>,
    #[cfg(target_os = "macos")]
    mac_clipboard: Mutex<Option<Arc<MacosClipboardService>>>,
    #[cfg(target_os = "macos")]
    mac_messages_watcher: Mutex<Option<MessagesOtpWatcher>>,
    #[cfg(target_os = "macos")]
    mac_background_activity: Mutex<Option<BackgroundActivityGuard>>,
    #[cfg(target_os = "linux")]
    linux_clipboard: Mutex<Option<Arc<LinuxClipboardService>>>,
}

pub(crate) fn write_desktop_prefs_to_dir(
    data_dir: &Path,
    prefs: &DesktopPrefs,
) -> Result<(), String> {
    let mut disk = prefs.clone();
    if disk.relay_credential.is_some() {
        disk.relay_token = None;
    }
    let json = serde_json::to_vec_pretty(&disk).map_err(|err| err.to_string())?;
    let path = data_dir.join("desktop_prefs.json");
    match std::fs::read(&path) {
        Ok(raw) => {
            if let Ok(previous) = serde_json::from_slice::<DesktopPrefs>(&raw) {
                let legacy = previous.relay_credential.is_none() && previous.relay_token.is_some();
                let cleared = prefs.relay_credential.is_none()
                    && prefs.relay_token.is_none()
                    && (previous.relay_credential.is_some() || previous.relay_token.is_some());
                let backup = if cleared || legacy && disk.relay_credential.is_some() {
                    let mut value: serde_json::Value =
                        serde_json::from_slice(&raw).map_err(|err| err.to_string())?;
                    let fields = value
                        .as_object_mut()
                        .ok_or("The desktop settings are not an object.")?;
                    fields.insert("relay_token".into(), serde_json::Value::Null);
                    let credential = if cleared {
                        serde_json::Value::Null
                    } else {
                        serde_json::json!(disk.relay_credential)
                    };
                    fields.insert("relay_credential".into(), credential);
                    serde_json::to_vec_pretty(&value).map_err(|err| err.to_string())?
                } else {
                    raw
                };
                write_prefs_file(&data_dir.join("desktop_prefs.json.bak"), &backup)?;
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(err.to_string()),
    }
    write_prefs_file(&path, &json)
}

fn restore_relay_credential(
    data_dir: &Path,
    prefs: &mut DesktopPrefs,
    damaged: bool,
) -> Result<(), String> {
    if let Some(id) = prefs.relay_credential {
        prefs.relay_token = Some(relay_credentials::read(data_dir, id)?);
    } else if let Some(token) = prefs.relay_token.as_deref() {
        let mut secure = prefs.clone();
        secure.relay_credential = Some(relay_credentials::store(data_dir, token)?);
        if !damaged {
            write_desktop_prefs_to_dir(data_dir, &secure)?;
        }
        *prefs = secure;
    }
    Ok(())
}

fn write_prefs_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))
        .map_err(|err| err.to_string())?;
    file.write_all(bytes).map_err(|err| err.to_string())?;
    file.as_file().sync_all().map_err(|err| err.to_string())?;
    file.persist(path).map_err(|err| err.error.to_string())?;
    Ok(())
}

/// Executes a read-modify-persist-commit transaction on [`DesktopPrefs`] strictly serialized
/// under `prefs_writer`.
///
/// Lock order: `prefs_writer` -> brief `prefs.read()` -> atomic disk write -> brief `prefs.write()`.
/// On disk write failure, in-memory `prefs` is left completely untouched.
pub(crate) fn mutate_prefs_transactional<F, R>(
    prefs: &Arc<RwLock<DesktopPrefs>>,
    prefs_writer: &Arc<Mutex<()>>,
    data_dir: &Path,
    mutate: F,
) -> Result<R, String>
where
    F: FnOnce(&mut DesktopPrefs) -> R,
{
    let _writer = lock_unpoisoned(prefs_writer);
    let mut candidate = read_unpoisoned(prefs).clone();
    let result = mutate(&mut candidate);
    write_desktop_prefs_to_dir(data_dir, &candidate)?;
    *write_unpoisoned(prefs) = candidate;
    Ok(result)
}

/// Derives the active runtime [`PrivacyPolicyConfig`] from committed [`DesktopPrefs`].
pub(crate) fn privacy_policy_from_prefs(prefs: &DesktopPrefs) -> PrivacyPolicyConfig {
    PrivacyPolicyConfig {
        capture_enabled: prefs.setup_completed && prefs.capture_enabled,
        excluded_app_ids: Vec::new(),
        excluded_app_substrings: prefs.excluded_apps.clone(),
    }
}

/// Mutates privacy preferences transactionally under `prefs_writer`, persists to disk, commits in
/// memory, and invokes `apply_runtime(&policy)` **inside** the `prefs_writer` critical section so
/// concurrent capture and exclusion updates can NEVER apply runtime policies out of order relative
/// to persisted preferences.
pub(crate) fn mutate_privacy_prefs_transactional<M, A>(
    prefs: &Arc<RwLock<DesktopPrefs>>,
    prefs_writer: &Arc<Mutex<()>>,
    data_dir: &Path,
    mutate: M,
    apply_runtime: A,
) -> Result<PrivacyPolicyConfig, String>
where
    M: FnOnce(&mut DesktopPrefs),
    A: FnOnce(&PrivacyPolicyConfig),
{
    let _writer = lock_unpoisoned(prefs_writer);
    let mut candidate = read_unpoisoned(prefs).clone();
    mutate(&mut candidate);
    let policy = privacy_policy_from_prefs(&candidate);
    write_desktop_prefs_to_dir(data_dir, &candidate)?;
    *write_unpoisoned(prefs) = candidate;
    apply_runtime(&policy);
    Ok(policy)
}

/// Registers browser native messaging manifests and updates `native_host_extension_ids` in a single
/// `prefs_writer` critical section so omitted (`None`) extension IDs always read the latest saved
/// IDs and concurrent registrations never desync manifests from persisted preferences.
pub(crate) fn register_browser_native_host_transactional<F>(
    prefs: &Arc<RwLock<DesktopPrefs>>,
    prefs_writer: &Arc<Mutex<()>>,
    data_dir: &Path,
    chrome_extension_ids: Option<Vec<String>>,
    register_fn: F,
) -> Result<otp_bridge::NativeHostRegistrationDto, String>
where
    F: FnOnce(&Path, &[String]) -> Result<otp_bridge::NativeHostRegistrationDto, String>,
{
    let validated_override = match chrome_extension_ids {
        Some(provided) => Some(otp_bridge::normalize_chrome_extension_ids(&provided)?),
        None => None,
    };

    let _writer = lock_unpoisoned(prefs_writer);
    let mut candidate = read_unpoisoned(prefs).clone();
    let effective_ids = match validated_override {
        Some(ids) => ids,
        None => candidate.native_host_extension_ids.clone(),
    };
    let result = register_fn(data_dir, &effective_ids)?;
    candidate.native_host_extension_ids = result.chrome_extension_ids.clone();
    write_desktop_prefs_to_dir(data_dir, &candidate)?;
    *write_unpoisoned(prefs) = candidate;
    Ok(result)
}

impl AppState {
    pub(crate) fn request_tray_refresh(&self) {
        if !self.shutting_down.load(Ordering::Acquire) {
            self.tray_refresh_notify.notify_one();
        }
    }

    fn request_ambient_hud_sync(&self) {
        if !self.shutting_down.load(Ordering::Acquire) {
            self.ambient_hud_notify.notify_one();
        }
    }

    fn enqueue_otp_clipboard_work(&self, work: OtpClipboardWork) {
        if !self.shutting_down.load(Ordering::Acquire) {
            let _ = self.otp_clipboard_tx.send(work);
        }
    }

    fn mutate_prefs_sync<F, R>(&self, mutate: F) -> Result<R, String>
    where
        F: FnOnce(&mut DesktopPrefs) -> R,
    {
        mutate_prefs_transactional(&self.prefs, &self.prefs_writer, &self.data_dir, mutate)
    }

    async fn mutate_prefs_async<F, R>(self: &Arc<Self>, mutate: F) -> Result<R, String>
    where
        F: FnOnce(&mut DesktopPrefs) -> R + Send + 'static,
        R: Send + 'static,
    {
        let st = Arc::clone(self);
        tokio::task::spawn_blocking(move || st.mutate_prefs_sync(mutate))
            .await
            .map_err(|e| e.to_string())?
    }

    fn set_platform_automatic_clipboard_sync(&self, enabled: bool) -> Result<bool, String> {
        if self.shutting_down.load(Ordering::Acquire) {
            return Err("Desktop host is shutting down.".into());
        }
        #[cfg(windows)]
        {
            let guard = lock_unpoisoned(&self.clipboard);
            let Some(service) = guard.as_ref() else {
                return Err("Clipboard watcher is unavailable.".into());
            };
            service.set_automatic_sync(enabled);
            Ok(enabled)
        }
        #[cfg(target_os = "macos")]
        {
            let guard = lock_unpoisoned(&self.mac_clipboard);
            let Some(service) = guard.as_ref() else {
                return Err("Clipboard watcher is unavailable.".into());
            };
            service.set_automatic_sync(enabled);
            Ok(enabled)
        }
        #[cfg(target_os = "linux")]
        {
            let guard = lock_unpoisoned(&self.linux_clipboard);
            let Some(service) = guard.as_ref() else {
                return Err("Clipboard watcher is unavailable.".into());
            };
            service.set_automatic_sync(enabled);
            Ok(enabled)
        }
        #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
        {
            let _ = enabled;
            Err("Clipboard watcher is unsupported on this platform.".into())
        }
    }

    fn effective_download_dir(&self) -> PathBuf {
        let prefs = read_unpoisoned(&self.prefs);
        prefs
            .download_dir
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| default_download_dir(&self.data_dir))
    }

    fn allowed_local_roots(&self) -> (Vec<PathBuf>, Vec<PathBuf>) {
        let roots = vec![
            default_download_dir(&self.data_dir),
            self.data_dir.join("staging"),
            self.data_dir.join("clipboard-downloads"),
        ];
        let mut exact = vec![self.effective_download_dir()];
        exact.extend(
            lock_unpoisoned(&self.recent_local_downloads)
                .iter()
                .cloned(),
        );
        for transfer in self.engine.list_transfers() {
            if let Some(dir) = transfer.save_dir {
                exact.push(dir);
            }
            exact.extend(transfer.saved_paths);
        }
        (roots, exact)
    }

    pub(crate) fn record(&self, item_id: &str) -> Result<PasteRecord, String> {
        let id = Uuid::parse_str(item_id).map_err(|e| e.to_string())?;
        self.engine
            .storage()
            .get_item(id)
            .map_err(|e| e.to_string())?
            .filter(|record| !record.is_deleted)
            .ok_or_else(|| "Clipboard item is no longer available".to_string())
    }

    pub(crate) fn peer_name_for(&self, id: DeviceId) -> String {
        self.engine
            .active_members()
            .into_iter()
            .find(|m| m.device_id == id)
            .map(|m| m.device_name)
            .unwrap_or_else(|| id.to_hex()[..8].to_string())
    }

    fn apply_privacy_to_services(&self, policy: PrivacyPolicyConfig) {
        self.engine.update_privacy_config(policy.clone());
        #[cfg(windows)]
        if let Some(svc) = lock_unpoisoned(&self.clipboard).as_ref() {
            svc.set_privacy_policy(policy.clone());
        }
        #[cfg(target_os = "macos")]
        {
            let service = lock_unpoisoned(&self.mac_clipboard).clone();
            if let Some(service) = service {
                service.set_privacy_policy(policy.clone());
            }
        }
        #[cfg(target_os = "linux")]
        if let Some(svc) = lock_unpoisoned(&self.linux_clipboard).as_ref() {
            svc.set_privacy_policy(policy);
        }
        #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
        let _ = policy;
    }

    async fn build_status_dto(&self, include_mcp_token: bool) -> StatusDto {
        let prefs = read_unpoisoned(&self.prefs).clone();
        let self_id = self.engine.device_id();
        let snap = self.engine.circle_snapshot();
        let (circle_id, circle_epoch) = snap
            .as_ref()
            .map(|s| {
                (
                    s.latest_epoch.body.circle_id.to_hex(),
                    s.latest_epoch.body.epoch,
                )
            })
            .unwrap_or_else(|| (String::new(), 0));

        let color_slots = self.engine.device_color_slots();
        let peers = live_presence(&self.engine)
            .await
            .peers
            .into_iter()
            .map(|p| {
                let (space_role, color_slot) = DeviceId::from_hex(&p.device_id)
                    .ok()
                    .map(|dev_id| {
                        let role = v5_commands::shelf::device_space_role_from_core(
                            self.engine.device_space_role(dev_id),
                        );
                        let slot = color_slots.get(&dev_id).copied().unwrap_or(0);
                        (role, slot)
                    })
                    .unwrap_or((DeviceSpaceRoleDto::Dual, 0));
                peer_dto(p, space_role, color_slot)
            })
            .collect();

        let (mcp_running, mcp_addr, mcp_token) = {
            let guard = lock_unpoisoned(&self.mcp_server);
            match guard.as_ref() {
                Some(srv) => (
                    true,
                    Some(format!("http://{}/mcp", srv.local_addr)),
                    include_mcp_token.then(|| srv.bearer_token.clone()),
                ),
                None => (false, None, None),
            }
        };

        let engine_for_blocking = Arc::clone(&self.engine);
        let (all_tags, autostart) = tokio::task::spawn_blocking(move || {
            let tags = engine_for_blocking
                .storage()
                .list_all_tags()
                .unwrap_or_default();
            let autostart = detect_os_autostart_enabled();
            (tags, autostart)
        })
        .await
        .unwrap_or_default();
        let prof = self.engine.local_profile();
        let relay_token_configured = prefs
            .relay_token
            .as_deref()
            .is_some_and(|t| !t.trim().is_empty());
        let wayland_exclusion_limited = {
            #[cfg(target_os = "linux")]
            {
                let pol = PrivacyPolicyConfig {
                    capture_enabled: prefs.setup_completed && prefs.capture_enabled,
                    excluded_app_ids: Vec::new(),
                    excluded_app_substrings: prefs.excluded_apps.clone(),
                };
                is_wayland_exclusion_limited(&pol)
            }
            #[cfg(not(target_os = "linux"))]
            {
                false
            }
        };

        let effective_hotkeys = prefs.effective_hotkeys();
        let legacy_hotkey = effective_hotkeys.legacy_hotkey();

        StatusDto {
            device_id: self_id.to_hex(),
            device_name: prof.device_name,
            platform: prof.platform.display_name().to_string(),
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            circle_id,
            circle_epoch,
            quic_addr: self.engine.local_quic_addr().to_string(),
            iroh_node_id: self.engine.iroh_node_id(),
            capture_enabled: prefs.setup_completed && prefs.capture_enabled,
            automatic_clipboard_sync: prefs.automatic_clipboard_sync,
            setup_completed: prefs.setup_completed,
            hotkey: legacy_hotkey,
            hotkeys: effective_hotkeys,
            local_only_delete: prefs.local_only_delete,
            // Match phone snapshots even when the user changes login items outside UniSync.
            autostart,
            url_previews_enabled: prefs.url_previews_enabled,
            incoming_sync_toasts: prefs.incoming_sync_toasts,
            auto_accept_files: prefs.auto_accept_files,
            download_dir: self.effective_download_dir().to_string_lossy().to_string(),
            media_ttl_days: prefs.media_ttl_days,
            max_storage_mb: prefs.max_storage_mb,
            sparkle_backend: sparkle_backend_label(),
            native_sparkle_active: native_sparkle_active()
                && effective_update_feed_url(None) == default_feed_url(),
            sparkle_feed_url: prefs.sparkle_feed_url,
            auto_check_updates: prefs.auto_check_updates,
            mcp_running,
            mcp_addr,
            mcp_token,
            relay_url: prefs.relay_url,
            relay_token_configured,
            hotkey_registered: self.hotkey_registered.load(Ordering::Relaxed),
            wayland_exclusion_limited,
            wayland_capture_unknown_source: prefs.wayland_capture_unknown_source,
            excluded_apps: prefs.excluded_apps,
            all_tags,
            peers,
            nearby_pairing: self.engine.nearby_pairing_prompt(),
            appearance: prefs.appearance,
            capture_now_available: true,
            native_clipboard: cfg!(any(windows, target_os = "macos", target_os = "linux")),
            paste_permission_granted: paste_permission_granted_now(),
            remote_arrivals: prefs.remote_arrivals,
            clipboard_download_policy: self.engine.clipboard_download_policy(),
        }
    }

    pub(crate) fn record_to_dto(&self, rec: &PasteRecord) -> PasteItemDto {
        let space_info = self
            .engine
            .get_item_space_info(rec.id)
            .unwrap_or_default();
        self.record_to_dto_with_space(rec, space_info)
    }

    pub(crate) fn record_to_dto_with_space(
        &self,
        rec: &PasteRecord,
        space_info: ItemSpaceInfo,
    ) -> PasteItemDto {
        record_to_dto_for_engine(&self.engine, rec, space_info)
    }

    pub(crate) async fn write_to_os_clipboard(
        &self,
        rec: PasteRecord,
        plain_text_only: bool,
    ) -> Result<(), String> {
        if self.quit_requested.load(Ordering::Acquire) || self.shutting_down.load(Ordering::Acquire)
        {
            return Err("UniSync is shutting down.".into());
        }
        #[cfg(windows)]
        {
            let (queued_tx, queued_rx) = if write_needs_blob_preparation(&rec, plain_text_only) {
                let (tx, rx) = tokio::sync::oneshot::channel();
                (Some(tx), Some(rx))
            } else {
                (None, None)
            };
            let completion = {
                let guard = lock_unpoisoned(&self.clipboard);
                let Some(svc) = guard.as_ref() else {
                    return Err("The Windows clipboard service is unavailable".into());
                };
                svc.enqueue_write_and_wait_with_queue_signal(rec, plain_text_only, queued_tx)
            };
            await_windows_clipboard_write(completion, queued_rx).await
        }
        #[cfg(target_os = "macos")]
        {
            let svc = lock_unpoisoned(&self.mac_clipboard).clone();
            if let Some(svc) = svc {
                svc.write_record_and_wait(&rec, plain_text_only)
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            } else if plain_text_only {
                mac_write_record_plain_text(&self.engine, &rec)
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            } else {
                mac_write_record_with_staging(&self.engine, &rec, self.data_dir.join("staging"))
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            }
        }
        #[cfg(target_os = "linux")]
        {
            let svc = lock_unpoisoned(&self.linux_clipboard)
                .clone()
                .ok_or_else(|| "The Linux clipboard service is unavailable".to_string())?;
            svc.write_record_and_wait(rec, plain_text_only)
                .await
                .map_err(|e| e.to_string())
        }
        #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
        {
            let _ = (rec, plain_text_only);
            Err("Clipboard writes are not supported on this desktop platform".into())
        }
    }
}

fn theme_to_window_theme(theme: Theme) -> Option<WindowTheme> {
    match theme {
        Theme::System => None,
        Theme::Dark => Some(WindowTheme::Dark),
        Theme::Light => Some(WindowTheme::Light),
    }
}

fn apply_theme(app: &AppHandle, theme: Theme) {
    let win_theme = theme_to_window_theme(theme);
    if let Some(state) = app.try_state::<Arc<AppState>>() {
        overlay_windows::apply_theme_to_all_windows_with_runtime(app, &state.overlays, win_theme);
    } else {
        overlay_windows::apply_theme_to_all_windows(app, win_theme);
    }
}

fn remember_external_paste_target(app: &AppHandle) {
    if let Some(state) = app.try_state::<Arc<AppState>>() {
        if let Some(target) = paste_target::capture_external() {
            *lock_unpoisoned(&state.last_external_paste_target) = Some(target);
        }
    }
}

/// Look up a single Paste Next item. The HUD query is capped at 100 rows,
/// and get_item alone also returns expired and locally hidden records.
fn load_paste_candidate(engine: &UniSyncEngine, id: Uuid) -> Result<Option<PasteRecord>, String> {
    let storage = engine.storage();
    let Some(record) = storage.get_item(id).map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    if (record.otp_info.is_some() && !event_pump::is_unconsumed_active_otp(&record))
        || !storage
            .is_clipboard_item_visible(id)
            .map_err(|e| e.to_string())?
    {
        return Ok(None);
    }
    Ok(Some(record))
}

fn load_stack_candidate(
    engine: &UniSyncEngine,
    id: Uuid,
    queued_as_otp: bool,
) -> Result<Option<PasteRecord>, String> {
    // DismissOtp removes the classification but leaves the original message.
    // A queued code must never fall through to the ordinary full-record writer.
    Ok(load_paste_candidate(engine, id)?.filter(|rec| !queued_as_otp || rec.otp_info.is_some()))
}

/// A missing row on the first page is not evidence of expiry. Only discard
/// confirmed inactive IDs, and never hold the dismissal lock during SQLite I/O.
fn prune_dismissed_otps(engine: &UniSyncEngine, dismissed: &Mutex<HashSet<Uuid>>) {
    let ids = lock_unpoisoned(dismissed).clone();
    let inactive: Vec<_> = ids
        .into_iter()
        .filter(|&id| match load_paste_candidate(engine, id) {
            Ok(Some(record)) => record.otp_info.is_none(),
            Ok(None) => true,
            Err(_) => false,
        })
        .collect();
    let mut guard = lock_unpoisoned(dismissed);
    for id in inactive {
        guard.remove(&id);
    }
}

/// Collects active, unexpired, non-deleted, unconsumed OTP records currently eligible for live
/// HUD/overlay display, respecting `otp_config.enabled` and optional per-session HUD dismissals
/// (pruning any dismissed IDs that are no longer live/unconsumed in storage).
pub(crate) fn collect_visible_active_otps(
    engine: &UniSyncEngine,
    hud_dismissed_otp_ids: Option<&Mutex<HashSet<Uuid>>>,
) -> Vec<PasteRecord> {
    if !engine.otp_config().enabled {
        return Vec::new();
    }
    let mut seen = hud_dismissed_otp_ids
        .map(|dismissed| {
            prune_dismissed_otps(engine, dismissed);
            lock_unpoisoned(dismissed).clone()
        })
        .unwrap_or_default();
    let mut visible = Vec::new();
    event_pump::scan_active_otp_pages(engine, |rec| {
        if event_pump::is_unconsumed_active_otp(&rec) && seen.insert(rec.id) {
            visible.push(rec);
        }
        visible.len() < 100
    });
    visible
}

/// Dismisses a single active OTP from the Ambient HUD satellite without touching Paste Stack,
/// Team Arrival Blades, remaining active OTPs, or clipboard history.
///
/// - When `item_id` is `Some(id)`, dismisses ONLY that single active OTP ID.
/// - When `item_id` is `None`, dismisses ONLY the single currently visible primary (top) active
///   OTP ID so any secondary active OTPs remain visible.
/// - Prunes previously dismissed IDs that are no longer active/unconsumed in storage.
pub(crate) fn dismiss_otp_from_hud(
    engine: &UniSyncEngine,
    hud_dismissed_otp_ids: &Mutex<HashSet<Uuid>>,
    item_id: Option<Uuid>,
) -> Option<Uuid> {
    if let Some(id) = item_id {
        prune_dismissed_otps(engine, hud_dismissed_otp_ids);
        load_live_manual_otp_record(engine, id).ok()?;
        lock_unpoisoned(hud_dismissed_otp_ids).insert(id);
        return Some(id);
    }
    let live = collect_visible_active_otps(engine, Some(hud_dismissed_otp_ids));
    let mut dismissed = lock_unpoisoned(hud_dismissed_otp_ids);
    let id = live.iter().find(|rec| !dismissed.contains(&rec.id))?.id;
    dismissed.insert(id);
    Some(id)
}

/// Reconciles `hud_dismissed_otp_ids` after saving [`OtpConfig`].
///
/// When OTP remains enabled, preserves dismissals for all still-active OTPs and ONLY prunes IDs
/// that have expired, been consumed, burned, or deleted so saving OTP settings never resurrects
/// previously dismissed OTP cards.
pub(crate) fn reconcile_hud_dismissed_otps_after_config_update(
    engine: &UniSyncEngine,
    hud_dismissed_otp_ids: &Mutex<HashSet<Uuid>>,
    updated: &OtpConfig,
) {
    if !updated.enabled {
        lock_unpoisoned(hud_dismissed_otp_ids).clear();
        return;
    }
    prune_dismissed_otps(engine, hud_dismissed_otp_ids);
}

/// Loads and validates an active, unexpired, non-deleted, unconsumed OTP record for manual
/// copy/paste. Must be called AFTER acquiring `paste_lock` so a concurrent burn, consume,
/// dismiss, delete, or expiry never races ahead and leaves a stale code written to the clipboard.
pub(crate) fn load_live_manual_otp_record(
    engine: &UniSyncEngine,
    item_id: Uuid,
) -> Result<PasteRecord, String> {
    load_paste_candidate(engine, item_id)?
        .filter(|rec| rec.otp_info.is_some())
        .ok_or_else(|| "Verification code is no longer available".to_string())
}

/// Records an active paste grace deadline for `item_id`, pruning any already-elapsed entries.
pub(crate) fn record_otp_paste_grace(
    otp_paste_grace_until: &Mutex<HashMap<Uuid, Instant>>,
    item_id: Uuid,
    deadline: Instant,
) {
    let now = Instant::now();
    let mut map = lock_unpoisoned(otp_paste_grace_until);
    map.retain(|_, &mut exp| exp > now);
    map.entry(item_id)
        .and_modify(|existing| {
            if deadline > *existing {
                *existing = deadline;
            }
        })
        .or_insert(deadline);
}

/// Returns the remaining paste grace duration for `item_id`, removing the entry once elapsed.
pub(crate) fn remaining_otp_paste_grace(
    otp_paste_grace_until: &Mutex<HashMap<Uuid, Instant>>,
    item_id: Uuid,
) -> Option<Duration> {
    let now = Instant::now();
    let mut map = lock_unpoisoned(otp_paste_grace_until);
    let remaining = map
        .get(&item_id)
        .copied()
        .and_then(|deadline| deadline.checked_duration_since(now));
    if remaining.is_none() {
        map.remove(&item_id);
    }
    remaining
}

/// Executes a manual OTP copy serialized under `paste_lock`, loading and validating the live OTP
/// record INSIDE `paste_lock` before touching the OS clipboard.
pub(crate) async fn copy_otp_item_with<WriteFn, WriteFut>(
    engine: &Arc<UniSyncEngine>,
    overlays: &overlay_windows::OverlayRuntimeState,
    paste_lock: &tokio::sync::Mutex<()>,
    item_id: Uuid,
    write_clipboard: WriteFn,
) -> Result<String, String>
where
    WriteFn: FnOnce(PasteRecord) -> WriteFut,
    WriteFut: std::future::Future<Output = Result<String, String>>,
{
    overlays.require_visible_content()?;
    let _paste = paste_lock.lock().await;
    overlays.require_visible_content()?;
    let eng = Arc::clone(engine);
    let rec = tokio::task::spawn_blocking(move || load_live_manual_otp_record(&eng, item_id))
        .await
        .map_err(|e| e.to_string())??;
    write_clipboard(rec).await
}

/// Both manual paste and Paste Next publish the deadline before releasing
/// the clipboard lock, including when Delete arrives during the keystroke.
async fn send_otp_paste_with_grace(
    _guard: &tokio::sync::MutexGuard<'_, ()>,
    deadlines: &Mutex<HashMap<Uuid, Instant>>,
    grace: Duration,
    item_id: Uuid,
    send: impl std::future::Future<Output = Result<(), String>>,
) -> Result<(), String> {
    send.await?;
    record_otp_paste_grace(deadlines, item_id, Instant::now() + grace);
    Ok(())
}

/// Keep the paste lock until the consumed state is visible to the next paste.
/// Clipboard cleanup runs after releasing the lock and honors the grace deadline.
async fn consume_pasted_otp(
    engine: &Arc<UniSyncEngine>,
    _guard: &tokio::sync::MutexGuard<'_, ()>,
    id: Uuid,
) -> Result<bool, String> {
    let burn = engine.otp_config().burn_after_paste;
    engine
        .consume_otp(id, burn)
        .await
        .map_err(|e| e.to_string())?;
    Ok(burn)
}

/// Executes the `paste_lock`-serialized critical section of `paste_otp_item`: acquires
/// `paste_lock` FIRST, re-validates privacy veil and loads the live OTP record INSIDE
/// `paste_lock`, writes it ephemerally to the clipboard, sends the paste keystroke, and records
/// the paste grace deadline BEFORE releasing `paste_lock` so immediate burn/delete/expiry events
/// defer clipboard clearing until after the paste grace period elapses.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn execute_paste_otp_critical_section<WriteFn, WriteFut, PasteFn, PasteFut>(
    engine: &Arc<UniSyncEngine>,
    overlays: &overlay_windows::OverlayRuntimeState,
    paste_lock: &tokio::sync::Mutex<()>,
    otp_paste_grace_until: &Mutex<HashMap<Uuid, Instant>>,
    paste_grace_duration: Duration,
    item_id: Uuid,
    write_clipboard: WriteFn,
    send_paste: PasteFn,
) -> Result<(Vec<String>, bool), String>
where
    WriteFn: FnOnce(PasteRecord) -> WriteFut,
    WriteFut: std::future::Future<Output = Result<String, String>>,
    PasteFn: FnOnce() -> PasteFut,
    PasteFut: std::future::Future<Output = Result<(), String>>,
{
    overlays.require_visible_content()?;
    let _paste = paste_lock.lock().await;
    overlays.require_visible_content()?;
    let eng = Arc::clone(engine);
    let rec = tokio::task::spawn_blocking(move || load_live_manual_otp_record(&eng, item_id))
        .await
        .map_err(|e| e.to_string())??;
    let fallback_codes = rec
        .otp_info
        .as_ref()
        .map(|o| vec![o.code.clone(), o.normalized_code.clone()])
        .unwrap_or_default();

    let _written = write_clipboard(rec).await?;
    send_otp_paste_with_grace(
        &_paste,
        otp_paste_grace_until,
        paste_grace_duration,
        item_id,
        send_paste(),
    )
    .await?;
    let burn = consume_pasted_otp(engine, &_paste, item_id).await?;
    Ok((fallback_codes, burn))
}

/// Pure/testable builder for [`overlay_windows::AmbientHudStateDto`] shared by production HUD
/// syncing and regression tests.
pub(crate) fn build_ambient_hud_state_for_engine(
    engine: &UniSyncEngine,
    overlays: &overlay_windows::OverlayRuntimeState,
    hud_dismissed_otp_ids: &Mutex<HashSet<Uuid>>,
) -> overlay_windows::AmbientHudStateDto {
    let otp_cfg = engine.otp_config();
    let mut active_otps: Vec<serde_json::Value> =
        collect_visible_active_otps(engine, Some(hud_dismissed_otp_ids))
            .iter()
            .filter_map(|rec| {
                let space_info = engine.get_item_space_info(rec.id).unwrap_or_default();
                serde_json::to_value(record_to_dto_for_engine(engine, rec, space_info)).ok()
            })
            .collect();
    let mut paste_stack = overlays.paste_stack_state_dto();
    let mut pending_team_offers: Vec<serde_json::Value> = engine
        .list_pending_team_offers()
        .into_iter()
        .map(v5_commands::team::team_arrival_offer_to_dto)
        .filter_map(|dto| serde_json::to_value(dto).ok())
        .collect();
    let privacy_veil = overlays.content_hidden();
    if privacy_veil {
        active_otps.clear();
        pending_team_offers.clear();
        paste_stack = paste_stack::PasteStackState::new().to_state_dto(paste_stack::now_unix_ms());
    }
    let work_safe = engine.get_spaces_state().work_safe;
    let mask_otp_by_default = otp_cfg.mask_by_default;

    overlay_windows::AmbientHudStateDto {
        active_otps,
        paste_stack,
        pending_team_offers,
        privacy_veil,
        work_safe,
        mask_otp_by_default,
    }
}

/// Builds the unified [`overlay_windows::AmbientHudStateDto`] (Satellite 1: OTP Pill,
/// Satellite 2: FIFO/LIFO Paste Stack HUD, Satellite 3: Team Arrival Blade) and updates
/// the lazy non-activating `ambient-hud` window (`CD-12`, `CD-15`).
pub(crate) fn build_ambient_hud_state(state: &Arc<AppState>) -> overlay_windows::AmbientHudStateDto {
    build_ambient_hud_state_for_engine(
        &state.engine,
        &state.overlays,
        &state.hud_dismissed_otp_ids,
    )
}

#[tauri::command]
async fn get_ambient_hud_state(
    window: tauri::WebviewWindow,
    state: State<'_, Arc<AppState>>,
    compact_stack_previews: Option<bool>,
) -> Result<overlay_windows::AmbientHudStateDto, String> {
    if compact_stack_previews == Some(true) && window.label() == overlay_windows::AMBIENT_HUD_LABEL
    {
        state
            .overlays
            .with_paste_stack(|stack| stack.enable_compact_previews());
    }
    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || build_ambient_hud_state(&state))
        .await
        .map_err(|err| err.to_string())
}

/// Schedules an off-main-thread rebuild of live OTP, Paste Stack, and Team Offer state for the
/// lazy `ambient-hud` window (coalesced via `ambient_hud_notify` so neither SQLite nor disk I/O
/// ever runs on the main UI thread or stalls the engine event pump).
pub(crate) fn sync_ambient_hud(_app: &AppHandle, state: &Arc<AppState>) {
    state.request_ambient_hud_sync();
}

fn sync_otp_pill_visibility(app: &AppHandle, state: &Arc<AppState>) {
    sync_ambient_hud(app, state);
}

fn otp_clipboard_codes(record: &PasteRecord) -> Result<(String, String), String> {
    let (display_code, paste_code) = if let Some(ref otp) = record.otp_info {
        let norm = otp.normalized_code.trim();
        let paste = if !norm.is_empty() {
            norm.to_string()
        } else {
            otp.code.trim().to_string()
        };
        (otp.code.trim().to_string(), paste)
    } else {
        let text = record
            .plain_text_preview()
            .unwrap_or_default()
            .trim()
            .to_string();
        (text.clone(), text)
    };
    if paste_code.is_empty() {
        return Err("Verification code is empty".into());
    }
    Ok((display_code, paste_code))
}

pub(crate) async fn write_ephemeral_otp_clipboard(
    state: &Arc<AppState>,
    record: &PasteRecord,
) -> Result<String, String> {
    if state.quit_requested.load(Ordering::Acquire) || state.shutting_down.load(Ordering::Acquire) {
        return Err("UniSync is shutting down.".into());
    }
    let (display_code, paste_code) = otp_clipboard_codes(record)?;
    #[cfg(windows)]
    {
        let code_for_win = paste_code.clone();
        let id = record.id.as_u128();
        tokio::task::spawn_blocking(move || write_otp_item_to_clipboard(id, &code_for_win))
            .await
            .map_err(|e| e.to_string())??;
    }
    #[cfg(target_os = "macos")]
    {
        let code_for_mac = paste_code.clone();
        let id = record.id.as_u128();
        tokio::task::spawn_blocking(move || mac_write_otp_item_to_pasteboard(id, &code_for_mac))
            .await
            .map_err(|e| e.to_string())??;
    }
    #[cfg(target_os = "linux")]
    {
        let code = paste_code.clone();
        let id = record.id.as_u128();
        tokio::task::spawn_blocking(move || {
            unisync_platform_linux::write_otp_item_to_clipboard(id, &code)
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        // A clipboard capture may contain the entire message, including other
        // representations. Send only the same normalized code we track for cleanup.
        let payload = plain_clipboard_record(state.engine.device_id(), paste_code.clone());
        state.write_to_os_clipboard(payload, true).await?;
    }

    lock_unpoisoned(&state.tracked_clipboard_otps).track(record.id, &display_code, &paste_code);
    Ok(paste_code)
}

/// Serializes draining `tracked_clipboard_otps` and running `clear_codes` under `paste_lock`
/// while respecting any active paste grace deadline (`otp_paste_grace_until`) so:
/// 1. Any concurrent in-flight `write_ephemeral_otp_clipboard` (which calls `track(...)` while
///    holding `paste_lock`) completes before `take(...)` runs, preventing missed clears or orphans;
/// 2. Immediate deletion/burn/expiry events during an active paste grace window defer the clear
///    until after the grace period elapses (sleeping WITHOUT holding `paste_lock`) instead of
///    wiping the clipboard before the target application reads Ctrl+V/Cmd+V.
pub(crate) async fn clear_tracked_otp_clipboard_with<F, Fut>(
    engine: &UniSyncEngine,
    paste_lock: &tokio::sync::Mutex<()>,
    tracked_clipboard_otps: &Mutex<otp_bridge::TrackedClipboardOtps>,
    otp_paste_grace_until: &Mutex<HashMap<Uuid, Instant>>,
    item_id: Uuid,
    fallback_codes: Vec<String>,
    clear_codes: F,
) where
    F: FnOnce(Vec<String>) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    loop {
        let grace_wait = {
            let _paste = paste_lock.lock().await;
            if let Some(delay) = remaining_otp_paste_grace(otp_paste_grace_until, item_id) {
                Some(delay)
            } else {
                let mut codes = lock_unpoisoned(tracked_clipboard_otps).take(item_id);
                if !engine.otp_config().auto_clear_clipboard_on_expiry {
                    return;
                }
                for code in fallback_codes {
                    let trimmed = code.trim();
                    if !trimmed.is_empty() && !codes.iter().any(|existing| existing == trimmed) {
                        codes.push(trimmed.to_string());
                    }
                }
                if !codes.is_empty() {
                    clear_codes(codes).await;
                }
                return;
            }
        };
        if let Some(delay) = grace_wait {
            tokio::time::sleep(delay).await;
        }
    }
}

pub(crate) async fn clear_tracked_otp_clipboard(
    state: &Arc<AppState>,
    item_id: Uuid,
    fallback_codes: Vec<String>,
) {
    clear_tracked_otp_clipboard_with(
        &state.engine,
        &state.paste_lock,
        &state.tracked_clipboard_otps,
        &state.otp_paste_grace_until,
        item_id,
        fallback_codes,
        |codes| async move {
            let _ =
                tokio::task::spawn_blocking(move || clear_native_otp_codes(item_id, codes)).await;
        },
    )
    .await;
}

fn clear_native_otp_codes(item_id: Uuid, codes: Vec<String>) {
    let item_id = item_id.as_u128();
    for code in codes {
        #[cfg(windows)]
        let cleared = clear_otp_item_if_matches(item_id, &code).unwrap_or(false);
        #[cfg(target_os = "macos")]
        let cleared = mac_clear_otp_item_if_matches(item_id, &code).unwrap_or(false);
        #[cfg(target_os = "linux")]
        let cleared =
            unisync_platform_linux::clear_otp_item_if_matches(item_id, &code).unwrap_or(false);
        #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
        let cleared = {
            let _ = (item_id, code);
            false
        };
        if cleared {
            break;
        }
    }
}

fn clear_otps_on_quit(state: &AppState) {
    if !state.engine.otp_config().auto_clear_clipboard_on_expiry {
        return;
    }
    let mut tracked = lock_unpoisoned(&state.tracked_clipboard_otps);
    let codes = tracked
        .tracked_ids()
        .into_iter()
        .map(|id| (id, tracked.take(id)))
        .collect::<Vec<_>>();
    drop(tracked);
    for (id, codes) in codes {
        clear_native_otp_codes(id, codes);
    }
}

fn sync_windows_notification_watcher(state: &Arc<AppState>) {
    #[cfg(windows)]
    {
        let enabled = state.engine.otp_config().enabled;
        if !enabled {
            let prev = lock_unpoisoned(&state.notification_watcher).take();
            drop(prev);
            let fresh = notification_access_status();
            *lock_unpoisoned(&state.notification_status) = fresh;
            return;
        }
        if lock_unpoisoned(&state.notification_watcher).is_some() {
            return;
        }
        let eng = state.engine.clone();
        let (watcher, report) = WindowsNotificationWatcher::try_start(move |input| {
            let eng = eng.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(err) = eng.capture_otp(input).await {
                    warn!("failed capturing Windows notification OTP: {err}");
                }
            });
        });
        *lock_unpoisoned(&state.notification_status) = report;
        let prev = std::mem::replace(&mut *lock_unpoisoned(&state.notification_watcher), watcher);
        drop(prev);
    }
    #[cfg(target_os = "macos")]
    {
        let enabled = state.engine.otp_config().enabled;
        if !enabled {
            let prev = lock_unpoisoned(&state.mac_messages_watcher).take();
            drop(prev);
            return;
        }
        if lock_unpoisoned(&state.mac_messages_watcher).is_some() {
            return;
        }
        if check_messages_access() != MessagesAccessStatus::Granted {
            return;
        }
        let st = state.clone();
        tauri::async_runtime::spawn(async move {
            if st.shutting_down.load(Ordering::Relaxed) || !st.engine.otp_config().enabled {
                return;
            }
            if lock_unpoisoned(&st.mac_messages_watcher).is_some() {
                return;
            }
            let eng = st.engine.clone();
            match MessagesOtpWatcher::start_default(move |input| {
                let eng = eng.clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(err) = eng.capture_otp(input).await {
                        warn!("failed capturing macOS Messages OTP: {err}");
                    }
                });
            }) {
                Ok(watcher) => {
                    let obsolete = {
                        let mut slot = lock_unpoisoned(&st.mac_messages_watcher);
                        if st.shutting_down.load(Ordering::Relaxed)
                            || !st.engine.otp_config().enabled
                            || slot.is_some()
                        {
                            Some(watcher)
                        } else {
                            *slot = Some(watcher);
                            None
                        }
                    };
                    if let Some(watcher) = obsolete {
                        watcher.stop().await;
                    }
                }
                Err(err) => {
                    warn!("failed starting macOS Messages OTP watcher: {err}");
                }
            }
        });
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = state;
    }
}

fn build_otp_capture_status(state: &Arc<AppState>) -> OtpCaptureStatusDto {
    let platform = if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    }
    .to_string();

    #[cfg(windows)]
    let (notification_access, notification_watcher_running, notification_detail) = {
        let running = lock_unpoisoned(&state.notification_watcher).is_some();
        let report = if running {
            lock_unpoisoned(&state.notification_status).clone()
        } else {
            let fresh = notification_access_status();
            *lock_unpoisoned(&state.notification_status) = fresh.clone();
            fresh
        };
        (report.access.as_str().to_string(), running, report.detail)
    };

    #[cfg(target_os = "macos")]
    let (notification_access, notification_watcher_running, notification_detail) = {
        let running = lock_unpoisoned(&state.mac_messages_watcher).is_some();
        match check_messages_access() {
            MessagesAccessStatus::Granted => (
                "allowed".to_string(),
                running,
                if running {
                    "macOS Messages (chat.db) read-only SMS OTP capture is active; transient NSPasteboard, Browser Extension, and IMAP Email bridge are active.".to_string()
                } else {
                    "Full Disk Access granted for macOS Messages (chat.db); enable smart OTP sync to start automatic SMS OTP capture.".to_string()
                },
            ),
            MessagesAccessStatus::NeedsFullDiskAccess => (
                "denied".to_string(),
                false,
                "Grant Full Disk Access in System Settings → Privacy & Security → Full Disk Access to enable automatic macOS Messages SMS OTP capture. Clipboard, Browser Extension, and IMAP Email bridge are active.".to_string(),
            ),
            MessagesAccessStatus::DatabaseNotFound => (
                "unavailable".to_string(),
                false,
                "macOS Messages database (~/Library/Messages/chat.db) was not found; Clipboard, Browser Extension, and IMAP Email bridge are active.".to_string(),
            ),
        }
    };

    #[cfg(not(any(windows, target_os = "macos")))]
    let (notification_access, notification_watcher_running, notification_detail) = (
        "unavailable".to_string(),
        false,
        "Desktop notification OTP capture is available on Windows; Clipboard OTP sync, Browser Extension, and IMAP Email bridge are active.".to_string(),
    );

    let watcher = state.engine.imap_watcher_status();
    let imap_running = watcher.running;
    let imap_last_error = watcher.last_error.map(str::to_owned)
        .or_else(|| lock_unpoisoned(&state.imap_last_error).clone());
    let imap_summary = match otp_bridge::load_sealed_imap_config(&state.data_dir) {
        Ok(Some(cfg)) => {
            otp_bridge::ImapOtpSummaryDto::from_config(&cfg, imap_running, imap_last_error)
        }
        Ok(None) => otp_bridge::ImapOtpSummaryDto {
            running: imap_running,
            last_error: imap_last_error,
            ..Default::default()
        },
        Err(err) => otp_bridge::ImapOtpSummaryDto {
            running: imap_running,
            last_error: Some(err),
            ..Default::default()
        },
    };

    let saved_ext_ids = read_unpoisoned(&state.prefs)
        .native_host_extension_ids
        .clone();
    let (native_host_registered, native_host_browsers, native_host_binary) =
        otp_bridge::inspect_native_host_status(&state.data_dir, &saved_ext_ids);

    OtpCaptureStatusDto {
        platform,
        notification_access,
        notification_watcher_running,
        notification_detail,
        imap_running,
        imap_summary,
        owner_ipc_running: lock_unpoisoned(&state.owner_ipc).is_some(),
        native_host_registered,
        native_host_browsers,
        native_host_binary,
        native_host_extension_ids: saved_ext_ids,
    }
}

fn ensure_window_on_visible_monitor(win: &tauri::WebviewWindow) {
    let Ok(monitors) = win.available_monitors() else {
        return;
    };
    let rects: Vec<((i32, i32), (u32, u32))> = monitors
        .into_iter()
        .map(|m| {
            let pos = m.position();
            let size = m.size();
            ((pos.x, pos.y), (size.width, size.height))
        })
        .collect();
    let Ok(pos) = win.outer_position() else {
        return;
    };
    let Ok(size) = win.outer_size() else {
        return;
    };
    if let Some((nx, ny)) =
        native_security::clamp_window_to_monitors((pos.x, pos.y), (size.width, size.height), &rects)
    {
        let _ = win.set_position(PhysicalPosition::new(nx, ny));
    }
}

/// Shows the centered Standard App Window (UniSync always runs as a standard native desktop window).
pub(crate) fn show_standard_window(app: &AppHandle, reset_geometry: bool, page: Option<&str>) {
    let Some(win) = app.get_webview_window("main") else {
        return;
    };
    remember_external_paste_target(app);

    if reset_geometry {
        let _ = win.set_size(LogicalSize::new(1040.0, 720.0));
        let _ = win.center();
    } else {
        ensure_window_on_visible_monitor(&win);
    }
    #[cfg(target_os = "macos")]
    let _ = app.show();
    let _ = win.unminimize();
    let _ = win.show();
    let _ = win.set_focus();

    if let Some(state) = app.try_state::<Arc<AppState>>() {
        if state.pending_ui_refresh.swap(false, Ordering::AcqRel) {
            let _ = app.emit_to(overlay_windows::MAIN_WINDOW_LABEL, "unisync://changed", ());
        }
    }
    let surface = match page {
        Some("send") => "send",
        Some("circle") => "circle",
        Some("settings") => "settings",
        _ => "standard",
    };
    let _ = app.emit("unisync://picker-shown", surface);
}

#[tauri::command]
fn open_standard(app: AppHandle, page: Option<String>) {
    show_standard_window(&app, false, page.as_deref());
}

fn should_hide_on_toggle(visible: bool, minimized: bool, focused: bool) -> bool {
    visible && !minimized && focused
}

fn toggle_main_window(app: &AppHandle) {
    let Some(win) = app.get_webview_window("main") else {
        return;
    };
    let visible = win.is_visible().unwrap_or(false);
    let minimized = win.is_minimized().unwrap_or(false);
    let focused = win.is_focused().unwrap_or(false);
    if should_hide_on_toggle(visible, minimized, focused) {
        let _ = win.hide();
    } else {
        show_standard_window(app, false, None);
    }
}

fn trigger_quick_overlay_from_hotkey(
    app: &AppHandle,
    state: &Arc<AppState>,
    mode: overlay_windows::OverlayMode,
) {
    let already_open = overlay_windows::QUICK_OVERLAY_LABELS.iter().any(|label| {
        app.get_webview_window(label)
            .is_some_and(|w| w.is_visible().unwrap_or(false))
    });
    if already_open && state.overlays.active_mode() == mode {
        overlay_windows::hide_quick_overlay(app, &state.overlays);
        return;
    }

    if already_open {
        if let Err(err) =
            overlay_windows::switch_quick_overlay_mode(app, &state.overlays, mode, None)
        {
            warn!("failed switching quick-overlay mode via hotkey: {err}");
        }
    } else {
        let payload = overlay_windows::OverlayOpenPayload::for_mode(mode);
        if let Err(err) = overlay_windows::open_quick_overlay(app, &state.overlays, payload) {
            warn!("failed opening quick-overlay via hotkey: {err}");
        }
    }
}

/// Central dispatcher for all 4 global shortcut actions (`CD-01`–`CD-05`).
pub(crate) fn handle_hotkey_action(app: &AppHandle, action: hotkeys::HotkeyAction) {
    let Some(state) = app.try_state::<Arc<AppState>>().map(|s| s.inner().clone()) else {
        return;
    };
    match action {
        hotkeys::HotkeyAction::CopiedStack | hotkeys::HotkeyAction::QuickShelf => {
            let mode = if action == hotkeys::HotkeyAction::CopiedStack {
                overlay_windows::OverlayMode::Stack
            } else {
                overlay_windows::OverlayMode::Shelf
            };
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                trigger_quick_overlay_from_hotkey(&app, &state, mode);
            });
        }
        hotkeys::HotkeyAction::PasteNext => {
            let app_clone = app.clone();
            let state_clone = state.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(err) =
                    v5_commands::stack::paste_stack_next_inner(&app_clone, &state_clone, false)
                        .await
                {
                    warn!("global Paste Next hotkey failed: {err}");
                }
            });
        }
        hotkeys::HotkeyAction::MainWindow => {
            toggle_main_window(app);
        }
    }
}

// -----------------------------------------------------------------------------
// Authenticated Loopback Overlay-IPC Listener (Wayland / CLI Overlay Triggers)
// -----------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
struct OverlayIpcEndpoint {
    port: u16,
    token: String,
    pid: u32,
}

fn overlay_ipc_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join(OVERLAY_IPC_FILE_NAME)
}

fn constant_time_eq_bytes(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn parse_cli_overlay_action_from_args<I, S>(args: I) -> Option<overlay_windows::OwnerIpcOverlayAction>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut iter = args.into_iter().skip(1);
    while let Some(arg) = iter.next() {
        let s = arg.as_ref().trim();
        if let Some(rest) = s.strip_prefix("--overlay=") {
            return overlay_windows::OwnerIpcOverlayAction::parse(rest);
        }
        if s == "--overlay" || s == "overlay" {
            if let Some(next) = iter.next() {
                return overlay_windows::OwnerIpcOverlayAction::parse(next.as_ref());
            }
        }
        if let Some(flag) = s.strip_prefix("--") {
            if matches!(flag, "stack" | "shelf" | "paste-next" | "copied-stack" | "quick-shelf") {
                return overlay_windows::OwnerIpcOverlayAction::parse(flag);
            }
        }
    }
    None
}

fn try_send_overlay_ipc_action(
    data_dir: &Path,
    action: &overlay_windows::OwnerIpcOverlayAction,
) -> bool {
    let path = overlay_ipc_file_path(data_dir);
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return false;
    };
    let Ok(endpoint) = serde_json::from_str::<OverlayIpcEndpoint>(&raw) else {
        return false;
    };
    if endpoint.port == 0 || endpoint.token.is_empty() {
        return false;
    }
    #[cfg(windows)]
    if endpoint.pid != 0 {
        let _ = unsafe {
            windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(endpoint.pid)
        };
    }
    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), endpoint.port);
    let Ok(mut stream) = std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(500))
    else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    let payload = format!("{} {}\n", endpoint.token, action.as_command_str());
    if stream.write_all(payload.as_bytes()).is_err() {
        return false;
    }
    let mut reply = String::new();
    let mut reader = std::io::BufReader::new(stream.take(32));
    std::io::BufRead::read_line(&mut reader, &mut reply).is_ok() && reply.trim() == "ok"
}

fn dispatch_owner_ipc_action(app: &AppHandle, action: overlay_windows::OwnerIpcOverlayAction) {
    let Some(state) = app.try_state::<Arc<AppState>>().map(|s| s.inner().clone()) else {
        return;
    };
    let app_for_main = app.clone();
    let state_for_main = state.clone();
    let run_action = move || {
        let st_paste = state_for_main.clone();
        let _ = overlay_windows::dispatch_owner_ipc_overlay_action(
            &app_for_main,
            &state_for_main.overlays,
            action,
            |app_h, main_action| match main_action {
                overlay_windows::OwnerIpcOverlayAction::ShowMain => {
                    show_standard_window(app_h, false, None);
                }
                overlay_windows::OwnerIpcOverlayAction::ToggleMain => {
                    toggle_main_window(app_h);
                }
                overlay_windows::OwnerIpcOverlayAction::OpenPage(page) => {
                    show_standard_window(app_h, false, Some(page.as_str()));
                }
                _ => {}
            },
            move |app_h| {
                let app_async = app_h.clone();
                let st_async = st_paste.clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(err) =
                        v5_commands::stack::paste_stack_next_inner(&app_async, &st_async, false)
                            .await
                    {
                        warn!("owner_ipc paste-next failed: {err}");
                    }
                });
                Ok(())
            },
        );
    };
    tauri::async_runtime::spawn(async move { run_action() });
}

struct OverlayTriggerListener {
    task: tauri::async_runtime::JoinHandle<()>,
    path: PathBuf,
}

impl OverlayTriggerListener {
    async fn start<F>(data_dir: &Path, on_action: F) -> std::io::Result<Self>
    where
        F: Fn(overlay_windows::OwnerIpcOverlayAction) + Send + Sync + 'static,
    {
        use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader as TokioBufReader};

        let listener =
            tokio::net::TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0))
                .await?;
        let port = listener.local_addr()?.port();
        let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        let endpoint = OverlayIpcEndpoint {
            port,
            token: token.clone(),
            pid: std::process::id(),
        };
        let path = overlay_ipc_file_path(data_dir);
        let tmp = path.with_extension(format!("tmp.{}", Uuid::new_v4().simple()));
        let json = serde_json::to_vec(&endpoint).map_err(std::io::Error::other)?;
        {
            let mut opts = std::fs::OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let mut file = opts.open(&tmp)?;
            file.write_all(&json)?;
            file.sync_all()?;
        }
        if let Err(err) = std::fs::rename(&tmp, &path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(err);
        }

        let callback = Arc::new(on_action);
        let expected_token = Arc::new(token);
        let conn_limit = Arc::new(tokio::sync::Semaphore::new(8));
        let task = tauri::async_runtime::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let Ok(permit) = conn_limit.clone().try_acquire_owned() else {
                    drop(stream);
                    continue;
                };
                let cb = callback.clone();
                let tok = expected_token.clone();
                tauri::async_runtime::spawn(async move {
                    let _permit = permit;
                    let (reader, mut writer) = stream.into_split();
                    let mut buf = Vec::with_capacity(MAX_OVERLAY_IPC_LINE_BYTES);
                    let mut limited =
                        TokioBufReader::new(reader.take(MAX_OVERLAY_IPC_LINE_BYTES as u64));
                    let read_res = tokio::time::timeout(
                        Duration::from_millis(800),
                        limited.read_until(b'\n', &mut buf),
                    )
                    .await;
                    if let Ok(Ok(_)) = read_res {
                        let line = String::from_utf8_lossy(&buf);
                        let trimmed = line.trim();
                        if let Some((provided, cmd)) = trimmed.split_once(' ') {
                            if constant_time_eq_bytes(provided.as_bytes(), tok.as_bytes()) {
                                if let Some(action) =
                                    overlay_windows::OwnerIpcOverlayAction::parse(cmd)
                                {
                                    cb(action);
                                    let _ = writer.write_all(b"ok\n").await;
                                    return;
                                }
                            }
                        }
                    }
                    let _ = writer.write_all(b"err\n").await;
                });
            }
        });

        Ok(Self { task, path })
    }

    fn stop(&mut self) {
        self.task.abort();
        let _ = std::fs::remove_file(&self.path);
    }
}

impl Drop for OverlayTriggerListener {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(windows)]
fn strip_windows_verbatim_prefix(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if let Some(stripped) = raw.strip_prefix(r"\\?\") {
        if !stripped.to_ascii_lowercase().starts_with(r"unc\") && stripped.len() < 260 {
            return PathBuf::from(stripped);
        }
    }
    path.to_path_buf()
}

#[cfg(windows)]
fn shell_execute_open(target_str: &std::ffi::OsStr) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::{w, PCWSTR};
    use windows::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};

    let target: Vec<u16> = target_str.encode_wide().chain([0]).collect();
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if result.0 as isize <= 32 {
        return Err(format!(
            "Windows couldn’t open this item (ShellExecute error {})",
            result.0 as isize
        ));
    }
    Ok(())
}

#[cfg(windows)]
fn reveal_in_windows_explorer(path: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::{ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems};

    let clean = strip_windows_verbatim_prefix(path);
    let wide: Vec<u16> = clean.as_os_str().encode_wide().chain([0]).collect();
    let com_hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let pidl = unsafe { ILCreateFromPathW(PCWSTR(wide.as_ptr())) };
    let res = if !pidl.is_null() {
        let hr = unsafe { SHOpenFolderAndSelectItems(pidl, None, 0) };
        unsafe { ILFree(Some(pidl)) };
        hr.map_err(|e| e.to_string())
    } else {
        Err("Failed resolving Explorer item path".into())
    };
    if com_hr.is_ok() {
        unsafe { CoUninitialize() };
    }
    if res.is_err() {
        if let Some(parent) = clean.parent() {
            return shell_execute_open(parent.as_os_str());
        }
    }
    res
}

fn open_in_os(path: &Path, reveal_parent: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        if reveal_parent {
            reveal_in_windows_explorer(path)
        } else {
            let clean = strip_windows_verbatim_prefix(path);
            shell_execute_open(clean.as_os_str())
        }
    }
    #[cfg(target_os = "macos")]
    {
        let mut cmd = std::process::Command::new("open");
        if reveal_parent {
            cmd.arg("-R");
        }
        let output = cmd.arg(path).output().map_err(|e| e.to_string())?;
        if output.status.success() {
            Ok(())
        } else {
            let error = String::from_utf8_lossy(&output.stderr);
            Err(if error.trim().is_empty() {
                format!("macOS couldn’t open this item ({})", output.status)
            } else {
                error.trim().to_owned()
            })
        }
    }
    #[cfg(target_os = "linux")]
    {
        linux_open_path(path, reveal_parent).map_err(|e| e.to_string())
    }
}

fn open_url_in_os(url: &tauri::Url) -> Result<(), String> {
    #[cfg(windows)]
    {
        shell_execute_open(std::ffi::OsStr::new(url.as_str()))
    }
    #[cfg(target_os = "macos")]
    {
        let output = std::process::Command::new("open")
            .arg(url.as_str())
            .output()
            .map_err(|e| e.to_string())?;
        if output.status.success() {
            Ok(())
        } else {
            let err = String::from_utf8_lossy(&output.stderr).trim().to_string();
            Err(if err.is_empty() {
                format!("macOS couldn’t open this link ({})", output.status)
            } else {
                err
            })
        }
    }
    #[cfg(target_os = "linux")]
    {
        linux_open_url(url.as_str()).map_err(|e| e.to_string())
    }
}

fn format_tray_status_label(
    setup_completed: bool,
    capture_enabled: bool,
    automatic_sync: bool,
    connected_peers: usize,
) -> (String, String) {
    let peer_word = if connected_peers == 1 { "peer" } else { "peers" };
    if !setup_completed {
        (
            "Finish setup to start syncing".into(),
            "UniSync — Finish setup".into(),
        )
    } else if !capture_enabled && !automatic_sync {
        (
            format!("Paused · Manual sync ({connected_peers} {peer_word})"),
            format!("UniSync — Paused ({connected_peers} {peer_word} connected)"),
        )
    } else if !capture_enabled {
        (
            format!("Capture paused · {connected_peers} {peer_word} connected"),
            format!("UniSync — Capture paused ({connected_peers} {peer_word})"),
        )
    } else if !automatic_sync {
        (
            format!("Manual sync · {connected_peers} {peer_word} connected"),
            format!("UniSync — Manual clipboard sync ({connected_peers} {peer_word})"),
        )
    } else if connected_peers == 0 {
        (
            "Listening · No peers connected".into(),
            "UniSync — Listening (no peers connected)".into(),
        )
    } else {
        (
            format!("Connected · {connected_peers} {peer_word} online"),
            format!("UniSync — {connected_peers} {peer_word} online"),
        )
    }
}

// AppIndicator ignores hover tooltips. Keep peer counts in the menu and
// use panel space only when capture or automatic sync is disabled.
#[cfg(any(target_os = "linux", test))]
fn linux_tray_title(
    setup_completed: bool,
    capture_enabled: bool,
    automatic_sync: bool,
) -> Option<&'static str> {
    match (setup_completed, capture_enabled, automatic_sync) {
        (true, false, false) => Some("Paused · Manual"),
        (true, false, true) => Some("Paused"),
        (true, true, false) => Some("Manual"),
        _ => None,
    }
}

async fn refresh_tray(app: &AppHandle, state: &Arc<AppState>) {
    if state.shutting_down.load(Ordering::Acquire) {
        return;
    }
    let connected_peers = state.engine.connected_peers().await.len();
    if state.shutting_down.load(Ordering::Acquire) {
        return;
    }
    let engine_for_attention = Arc::clone(&state.engine);
    let attention = tokio::task::spawn_blocking(move || {
        event_pump::TrayAttentionSnapshot::collect(&engine_for_attention)
    })
    .await
    .unwrap_or_default();
    if state.shutting_down.load(Ordering::Acquire) {
        return;
    }
    let handles = lock_unpoisoned(&state.tray_handles).clone();
    let prefs = Arc::clone(&state.prefs);
    let shutting_down = Arc::clone(&state.shutting_down);
    let app_for_main = app.clone();
    let _ = app.run_on_main_thread(move || {
        if shutting_down.load(Ordering::Acquire) {
            return;
        }
        let (setup_completed, capture_enabled, automatic_sync) = {
            let p = read_unpoisoned(&prefs);
            (
                p.setup_completed,
                p.capture_enabled,
                p.automatic_clipboard_sync,
            )
        };
        let (base_label, base_tooltip) = format_tray_status_label(
            setup_completed,
            capture_enabled,
            automatic_sync,
            connected_peers,
        );
        let (status_label, tooltip) =
            event_pump::format_tray_with_attention(base_label, base_tooltip, &attention);
        if let Some(handles) = handles {
            let _ = handles.status_item.set_text(&status_label);
            let _ = handles
                .capture_item
                .set_checked(setup_completed && capture_enabled);
            let _ = handles.auto_sync_item.set_checked(automatic_sync);
        }
        if let Some(tray) = app_for_main.tray_by_id(TRAY_ID) {
            let _ = tray.set_tooltip(Some(&tooltip));
            #[cfg(target_os = "macos")]
            let _ = tray.set_title(event_pump::macos_tray_badge_title(&attention));
            #[cfg(target_os = "linux")]
            let _ = tray.set_title(linux_tray_title(
                setup_completed,
                capture_enabled,
                automatic_sync,
            ));
        }
    });
}

fn resolve_relay_token_update(
    existing: Option<String>,
    incoming: Option<String>,
    clear_token: Option<bool>,
) -> Option<String> {
    if clear_token == Some(true) {
        return None;
    }
    match incoming {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        None => existing,
    }
}

// -----------------------------------------------------------------------------
// Tauri Commands — Clipboard & History
// -----------------------------------------------------------------------------

fn member_view(member: &DeviceProfile) -> MemberView {
    MemberView {
        device_id: member.device_id.to_hex(),
        device_name: member.device_name.clone(),
        platform: member.platform.display_name().to_string(),
        iroh_node_id: member.iroh_node_id.clone(),
        endpoints: member
            .endpoints
            .iter()
            .filter_map(|endpoint| format_socket(&endpoint.ip, endpoint.port))
            .collect(),
    }
}

fn discovered_view(peer: &DiscoveredPeer) -> DiscoveredView {
    let endpoints: Vec<String> = peer
        .endpoints
        .iter()
        .filter_map(|endpoint| format_socket(&endpoint.ip, endpoint.port))
        .collect();
    DiscoveredView {
        device_id: peer.device_id.to_hex(),
        device_name: peer.device_name.clone(),
        platform: peer.platform.display_name().to_string(),
        addr: endpoints.first().cloned(),
        iroh_node_id: peer.iroh_node_id.clone(),
        has_direct_endpoint: !endpoints.is_empty(),
        supports_nearby_pairing: peer.supports_nearby_pairing,
    }
}

fn diagnostics_view(diag: &unisync_core::PeerDiagnostics) -> DiagnosticsView {
    DiagnosticsView {
        last_seen_ms: diag.last_seen_ms,
        last_connected_ms: diag.last_connected_ms,
        last_error: diag.last_error.clone(),
        next_retry_ms: diag.next_retry_ms,
    }
}

async fn live_presence(engine: &Arc<UniSyncEngine>) -> unisync_presence::PresenceSnapshot {
    let connected = engine
        .connected_peers()
        .await
        .into_iter()
        .map(|(id, tier)| (id.to_hex(), format!("{tier:?}")))
        .collect::<Vec<_>>();
    let discovered = engine
        .discovered_peers()
        .iter()
        .map(discovered_view)
        .collect::<Vec<_>>();
    let members = engine.active_members();
    let mut diagnostics = HashMap::new();
    for member in &members {
        diagnostics.insert(
            member.device_id.to_hex(),
            diagnostics_view(&engine.peer_diagnostics(member.device_id)),
        );
    }
    let member_views = members.iter().map(member_view).collect::<Vec<_>>();
    assemble_presence(
        &engine.device_id().to_hex(),
        &member_views,
        &connected,
        &discovered,
        &diagnostics,
    )
}

fn peer_dto(peer: PeerPresence, space_role: DeviceSpaceRoleDto, color_slot: u8) -> PeerDto {
    PeerDto {
        device_id: peer.device_id,
        device_name: peer.device_name,
        platform: peer.platform,
        is_self: peer.is_self,
        connected: peer.connected,
        transport_tier: peer.transport_tier,
        iroh_node_id: peer.iroh_node_id,
        endpoints: peer.endpoints,
        seen_on_lan: peer.seen_on_lan,
        last_seen_ms: peer.last_seen_ms,
        last_connected_ms: peer.last_connected_ms,
        last_error: peer.last_error,
        next_retry_ms: peer.next_retry_ms,
        direct_lookup_ready: peer.direct_lookup_ready,
        direct_close_reason: peer.direct_close_reason,
        iroh_lookup_ready: peer.iroh_lookup_ready,
        iroh_close_reason: peer.iroh_close_reason,
        space_role,
        color_slot,
        latency_ms: None,
    }
}

#[tauri::command]
async fn get_status(
    window: tauri::WebviewWindow,
    state: State<'_, Arc<AppState>>,
    include_mcp_token: Option<bool>,
) -> Result<StatusDto, String> {
    let include =
        window.label() == overlay_windows::MAIN_WINDOW_LABEL && include_mcp_token.unwrap_or(true);
    Ok(state.build_status_dto(include).await)
}

#[tauri::command]
fn reveal_mcp_token(
    window: tauri::WebviewWindow,
    state: State<'_, Arc<AppState>>,
) -> Result<Option<String>, String> {
    if window.label() != overlay_windows::MAIN_WINDOW_LABEL {
        return Err("Reveal the MCP token in the main UniSync window.".into());
    }
    Ok(lock_unpoisoned(&state.mcp_server)
        .as_ref()
        .map(|server| server.bearer_token.clone()))
}

#[tauri::command]
async fn reveal_desktop_log(state: State<'_, Arc<AppState>>) -> Result<(), String> {
    let dir = state.data_dir.clone();
    tokio::task::spawn_blocking(move || {
        let log = dir.join("desktop.log");
        if !log.is_file() {
            return Err("No desktop diagnostics have been recorded yet.".into());
        }
        open_in_os(&log, true)
    })
    .await
    .map_err(|err| err.to_string())?
}

#[tauri::command]
fn take_startup_notices(window: tauri::WebviewWindow, state: State<'_, Arc<AppState>>) -> Vec<String> {
    if window.label() != overlay_windows::MAIN_WINDOW_LABEL {
        return Vec::new();
    }
    std::mem::take(&mut *lock_unpoisoned(&state.startup_notices))
}

#[tauri::command]
fn get_appearance(state: State<'_, Arc<AppState>>) -> Appearance {
    read_unpoisoned(&state.prefs).appearance
}

#[tauri::command]
async fn set_appearance(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    theme: Theme,
    accent: Accent,
    density: Density,
) -> Result<(), String> {
    let next = Appearance {
        theme,
        accent,
        density,
    };
    state
        .inner()
        .mutate_prefs_async(move |prefs| {
            prefs.appearance = next;
        })
        .await?;
    apply_theme(&app, theme);
    let _ = app.emit(overlay_windows::EVENT_APPEARANCE_CHANGED, next);
    Ok(())
}

#[tauri::command]
fn get_clipboard_download_policy(
    state: State<'_, Arc<AppState>>,
) -> ClipboardDownloadPolicyState {
    state.engine.clipboard_download_policy()
}

#[tauri::command]
async fn set_clipboard_download_policy(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    policy: ClipboardDownloadPolicy,
    apply_to_circle: bool,
) -> Result<ClipboardDownloadPolicyState, String> {
    let updated = state
        .engine
        .set_clipboard_download_policy(policy, apply_to_circle)
        .map_err(|e| e.to_string())?;
    let _ = app.emit("unisync://changed", ());
    Ok(updated)
}

#[tauri::command]
async fn keep_clipboard_item_offline(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    item_id: String,
) -> Result<PasteItemDto, String> {
    let id = Uuid::parse_str(&item_id).map_err(|e| e.to_string())?;
    state
        .engine
        .keep_clipboard_item_offline(id)
        .await
        .map_err(|e| e.to_string())?;
    let _ = app.emit("unisync://changed", ());
    Ok(state.record_to_dto(&state.record(&item_id)?))
}

#[tauri::command]
async fn set_remote_arrivals(
    state: State<'_, Arc<AppState>>,
    enabled: bool,
) -> Result<(), String> {
    state
        .inner()
        .mutate_prefs_async(move |prefs| {
            prefs.remote_arrivals = enabled;
        })
        .await
}

async fn capture_clipboard(state: &Arc<AppState>) -> Result<bool, String> {
    let prefs = read_unpoisoned(&state.prefs).clone();
    if !prefs.setup_completed {
        return Err("Complete initial setup before capturing the clipboard".into());
    }
    let policy = PrivacyPolicyConfig {
        capture_enabled: true,
        excluded_app_ids: Vec::new(),
        excluded_app_substrings: prefs.excluded_apps,
    };
    let snapshot = tokio::task::spawn_blocking(move || manual_capture::read(&policy))
        .await
        .map_err(|e| e.to_string())??;
    #[cfg(windows)]
    let captured_seq = snapshot.win32_seq;

    let engine = &state.engine;
    let result = if !snapshot.files.is_empty() {
        engine
            .capture_manual_files(snapshot.files, &snapshot.probe)
            .await
    } else if let Some((data, mime, width, height)) = snapshot.image {
        engine
            .capture_manual_image(data, mime, width, height, None, &snapshot.probe)
            .await
    } else if snapshot.text.is_some() || snapshot.html.is_some() || snapshot.rtf.is_some() {
        engine
            .capture_manual_text(
                snapshot.text.unwrap_or_default(),
                snapshot.html,
                snapshot.rtf,
                &snapshot.probe,
            )
            .await
    } else {
        return Ok(false);
    };
    let captured = result
        .map(|record| record.is_some())
        .map_err(|e| e.to_string())?;
    #[cfg(windows)]
    if captured {
        if let Some(seq) = captured_seq {
            if let Some(svc) = lock_unpoisoned(&state.clipboard).as_ref() {
                svc.mark_sequence_captured(seq);
            }
        }
    }
    Ok(captured)
}

#[tauri::command]
async fn capture_now(state: State<'_, Arc<AppState>>) -> Result<bool, String> {
    capture_clipboard(&state).await
}

fn batch_records_to_dtos(state: &AppState, records: &[PasteRecord]) -> Vec<PasteItemDto> {
    batch_records_to_dtos_for_engine(&state.engine, records)
}

fn peer_name_for_engine(engine: &UniSyncEngine, id: DeviceId) -> String {
    engine
        .active_members()
        .into_iter()
        .find(|m| m.device_id == id)
        .map(|m| m.device_name)
        .unwrap_or_else(|| id.to_hex()[..8].to_string())
}

fn record_to_dto_for_engine(
    engine: &UniSyncEngine,
    rec: &PasteRecord,
    space_info: ItemSpaceInfo,
) -> PasteItemDto {
    record_to_dto_with_origin(
        engine,
        rec,
        space_info,
        peer_name_for_engine(engine, rec.origin_device_id),
    )
}

fn record_to_dto_with_origin(
    engine: &UniSyncEngine,
    rec: &PasteRecord,
    space_info: ItemSpaceInfo,
    origin_device_name: String,
) -> PasteItemDto {
    let (confirmed, gated) = engine
        .clipboard_delivery_receipts(rec.id)
        .unwrap_or_default();
    let html_content = rec
        .representations
        .iter()
        .find(|r| r.rep_type == PasteType::Html)
        .and_then(|r| r.inline_data.as_ref())
        .and_then(|b| std::str::from_utf8(b).ok())
        .map(|s| s.to_string());

    let blob_ref = rec
        .representations
        .iter()
        .filter(|rep| rep.rep_type == rec.primary_type)
        .find_map(|rep| rep.blob_ref.as_ref())
        .or_else(|| rec.representations.iter().find_map(|rep| rep.blob_ref.as_ref()));
    let rich_source = html_content.clone().or_else(|| {
        rec.representations
            .iter()
            .find(|r| r.rep_type == PasteType::Rtf)
            .and_then(|r| r.inline_data.as_ref())
            .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
    });

    let (file_name, file_entries, thumbnail_data_url, blob_cached_locally) = match blob_ref {
        Some(b) => {
            let thumb = b.thumbnail_bytes.as_deref().and_then(image_preview::thumbnail);
            let cached = engine.bundle_available(b);
            let entries = b
                .file_manifest
                .iter()
                .map(|e| FileEntryDto {
                    relative_path: e.relative_path.clone(),
                    size_bytes: e.size_bytes,
                    is_dir: e.is_dir,
                })
                .collect();
            (b.file_name.clone(), entries, thumb, cached)
        }
        None => (None, Vec::new(), None, true),
    };

    let ocr_status = if rec.primary_type == PasteType::Image {
        rec.ocr_text.as_deref().map(|text| {
            if text.trim().is_empty() {
                "none"
            } else {
                "ready"
            }
        })
    } else {
        Some("none")
    };

    PasteItemDto {
        id: rec.id.to_string(),
        origin_device_id: rec.origin_device_id.to_hex(),
        origin_device_name,
        created_ms: rec.created_hlc.physical_ms,
        updated_ms: rec.updated_hlc.physical_ms,
        updated_logical: rec.updated_hlc.logical,
        copied_ms: rec.last_copied_hlc().physical_ms,
        copied_logical: rec.last_copied_hlc().logical,
        primary_type: format!("{:?}", rec.primary_type),
        preview_text: rec.plain_text_preview().unwrap_or_default(),
        html_content,
        rich_source,
        source_app_id: rec.source_app_id.clone(),
        source_app_name: rec.source_app_name.clone(),
        is_code_snippet: rec.is_code_snippet,
        code_language: rec.code_language.clone(),
        color_info: rec.color_info.clone(),
        is_pinned: rec.is_pinned,
        tags: rec.tags.clone(),
        ocr_text: rec.ocr_text.clone(),
        url_title: rec.url_title.clone(),
        total_size_bytes: rec.total_size_bytes,
        file_name,
        file_entries,
        manifest_spilled: rec.representations.iter().any(|r| r.mime_type == unisync_core::SPILLED_MANIFEST_MIME),
        thumbnail_data_url,
        image_width: blob_ref.and_then(|blob| blob.image_width),
        image_height: blob_ref.and_then(|blob| blob.image_height),
        mime_type: rec
            .representations
            .iter()
            .find(|r| r.rep_type == rec.primary_type)
            .map(|r| r.mime_type.clone()),
        blob_cached_locally,
        kept_offline: engine.clipboard_item_kept_offline(rec.id),
        gated_peer_ids: gated.into_iter().map(|id| id.to_hex()).collect(),
        acked_peer_ids: confirmed.into_iter().map(|id| id.to_hex()).collect(),
        otp_info: rec.otp_info.clone(),
        expires_at_ms: rec.expires_at_ms,
        smart_lens: classify_smart_lens(rec).as_str().to_string(),
        detected_entities: detect_entities(rec),
        review_version: UniSyncEngine::team_clip_review_version(rec, space_info.space_id),
        space_id: SpaceIdDto::from(space_info.space_id),
        is_bridged: space_info.is_bridged,
        bridged_expires_at_ms: space_info.bridged_expires_at_ms,
        ocr_status,
    }
}

fn batch_records_to_dtos_for_engine(
    engine: &UniSyncEngine,
    records: &[PasteRecord],
) -> Vec<PasteItemDto> {
    let ids: Vec<Uuid> = records.iter().map(|r| r.id).collect();
    let space_map = engine.get_items_space_info(&ids).unwrap_or_default();
    let peer_names: HashMap<_, _> = engine
        .active_members()
        .into_iter()
        .map(|peer| (peer.device_id, peer.device_name))
        .collect();
    records
        .iter()
        .map(|record| {
            let info = space_map.get(&record.id).copied().unwrap_or_default();
            let origin = peer_names
                .get(&record.origin_device_id)
                .cloned()
                .unwrap_or_else(|| record.origin_device_id.to_hex()[..8].to_string());
            record_to_dto_with_origin(engine, record, info, origin)
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn build_shelf_search_filter(
    query: Option<String>,
    tag: Option<String>,
    paste_type: Option<String>,
    kind: Option<String>,
    smart_lens: Option<String>,
    pinned_only: bool,
    origin_device_id: Option<String>,
    space_id: Option<String>,
    sort_order: Option<String>,
    limit: u32,
    offset: u32,
) -> Result<ShelfSearchFilter, String> {
    let pt = paste_type.as_deref().and_then(|s| match s {
        "Text" => Some(PasteType::Text),
        "Url" => Some(PasteType::Url),
        "Html" => Some(PasteType::Html),
        "File" => Some(PasteType::File),
        "Image" => Some(PasteType::Image),
        "Rtf" => Some(PasteType::Rtf),
        "Color" => Some(PasteType::Color),
        _ => None,
    });
    let parsed_lens = smart_lens
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .and_then(SmartLens::from_str_loose);
    let trimmed_kind = kind
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let (effective_paste_type, effective_clip_kind) =
        if parsed_lens.is_none() && trimmed_kind.is_some() {
            (None, trimmed_kind.and_then(ClipKindFilter::from_str_loose))
        } else {
            (pt, None)
        };
    let parsed_origin = match origin_device_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(hex_id) => Some(DeviceId::from_hex(hex_id).map_err(|e| e.to_string())?),
        None => None,
    };
    let parsed_space = space_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|raw| match raw.to_ascii_lowercase().as_str() {
            "personal" => Some(SpaceId::Personal),
            "work" => Some(SpaceId::Work),
            _ => None,
        });
    let parsed_sort = match sort_order
        .as_deref()
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("chronological") | Some("chronological_only") => SortOrder::ChronologicalOnly,
        _ => SortOrder::PinnedFirst,
    };
    let normalized_tag = tag
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    Ok(ShelfSearchFilter {
        query,
        tag: normalized_tag,
        paste_type: effective_paste_type,
        clip_kind: effective_clip_kind,
        smart_lens: parsed_lens,
        active_otp_only: false,
        pinned_only,
        limit,
        offset,
        origin_device_id: parsed_origin,
        space_id: parsed_space,
        sort_order: parsed_sort,
    })
}

#[allow(clippy::too_many_arguments)]
fn execute_search_items_page(
    engine: &UniSyncEngine,
    query: Option<String>,
    tag: Option<String>,
    paste_type: Option<String>,
    kind: Option<String>,
    smart_lens: Option<String>,
    pinned_only: bool,
    origin_device_id: Option<String>,
    space_id: Option<String>,
    sort_order: Option<String>,
    limit: Option<u32>,
    cursor: Option<String>,
    include_total: Option<bool>,
) -> Result<HistoryPageDto, String> {
    let effective_limit = limit.unwrap_or(60).clamp(1, 500);
    let filter = build_shelf_search_filter(
        query,
        tag,
        paste_type,
        kind,
        smart_lens,
        pinned_only,
        origin_device_id,
        space_id,
        sort_order,
        effective_limit,
        0,
    )?;
    let parsed_cursor = match cursor {
        Some(raw) => Some(HistoryCursor::decode(&raw).map_err(|e| e.to_string())?),
        None => None,
    };
    let should_include_total = include_total
        .unwrap_or_else(|| parsed_cursor.is_none() || !filter.uses_post_filter_lens());
    let page = engine
        .search_page(&filter, parsed_cursor.as_ref(), should_include_total)
        .map_err(|e| e.to_string())?;
    Ok(HistoryPageDto {
        items: batch_records_to_dtos_for_engine(engine, &page.items),
        next_cursor: page.next_cursor.map(|c| c.encode()),
        has_more: page.has_more,
        total_count: page.total_count,
    })
}

#[allow(clippy::too_many_arguments)]
async fn run_search_items(
    state: Arc<AppState>,
    query: Option<String>,
    tag: Option<String>,
    paste_type: Option<String>,
    kind: Option<String>,
    smart_lens: Option<String>,
    pinned_only: bool,
    origin_device_id: Option<String>,
    space_id: Option<String>,
    sort_order: Option<String>,
    limit: u32,
    offset: u32,
) -> Result<Vec<PasteItemDto>, String> {
    let filter = build_shelf_search_filter(
        query,
        tag,
        paste_type,
        kind,
        smart_lens,
        pinned_only,
        origin_device_id,
        space_id,
        sort_order,
        limit,
        offset,
    )?;
    tokio::task::spawn_blocking(move || {
        let records = state
            .engine
            .search_extended(&filter)
            .map_err(|e| e.to_string())?;
        Ok(batch_records_to_dtos(&state, &records))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn search_items_page(
    state: State<'_, Arc<AppState>>,
    query: Option<String>,
    tag: Option<String>,
    paste_type: Option<String>,
    kind: Option<String>,
    smart_lens: Option<String>,
    pinned_only: Option<bool>,
    origin_device_id: Option<String>,
    space_id: Option<String>,
    sort_order: Option<String>,
    limit: Option<u32>,
    cursor: Option<String>,
    include_total: Option<bool>,
) -> Result<HistoryPageDto, String> {
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || {
        execute_search_items_page(
            &engine,
            query,
            tag,
            paste_type,
            kind,
            smart_lens,
            pinned_only.unwrap_or(false),
            origin_device_id,
            space_id,
            sort_order,
            limit,
            cursor,
            include_total,
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn search_items(
    state: State<'_, Arc<AppState>>,
    query: Option<String>,
    tag: Option<String>,
    paste_type: Option<String>,
    kind: Option<String>,
    smart_lens: Option<String>,
    pinned_only: Option<bool>,
    origin_device_id: Option<String>,
    space_id: Option<String>,
    sort_order: Option<String>,
    limit: Option<u32>,
    offset: Option<u32>,
) -> Result<Vec<PasteItemDto>, String> {
    run_search_items(
        state.inner().clone(),
        query,
        tag,
        paste_type,
        kind,
        smart_lens,
        pinned_only.unwrap_or(false),
        origin_device_id,
        space_id,
        sort_order,
        limit.unwrap_or(80),
        offset.unwrap_or(0),
    )
    .await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn list_items(
    state: State<'_, Arc<AppState>>,
    query: Option<String>,
    tag: Option<String>,
    paste_type: Option<String>,
    kind: Option<String>,
    smart_lens: Option<String>,
    pinned_only: Option<bool>,
    origin_device_id: Option<String>,
    space_id: Option<String>,
    sort_order: Option<String>,
    limit: Option<u32>,
    offset: Option<u32>,
) -> Result<Vec<PasteItemDto>, String> {
    run_search_items(
        state.inner().clone(),
        query,
        tag,
        paste_type,
        kind,
        smart_lens,
        pinned_only.unwrap_or(false),
        origin_device_id,
        space_id,
        sort_order,
        limit.unwrap_or(80),
        offset.unwrap_or(0),
    )
    .await
}

#[derive(Serialize)]
struct HistorySummary {
    active_otps: usize,
}

// Only the Codes chip uses this count. Let the indexed history query count
// matching records and apply Work Safe and temporary bridge visibility.
fn history_code_count(
    engine: &UniSyncEngine,
    origin_device_id: Option<String>,
    space_id: Option<String>,
) -> Result<HistorySummary, String> {
    let filter = build_shelf_search_filter(
        None, None, None, None, None, false, origin_device_id, space_id, None, 1, 0,
    )?.with_active_otp_only(true);
    let page = engine.search_page(&filter, None, true).map_err(|err| err.to_string())?;
    Ok(HistorySummary {
        active_otps: page.total_count.ok_or("Code count unavailable")?,
    })
}

#[tauri::command]
async fn history_summary(
    state: State<'_, Arc<AppState>>,
    origin_device_id: Option<String>,
    space_id: Option<String>,
) -> Result<HistorySummary, String> {
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || history_code_count(&engine, origin_device_id, space_id))
        .await
        .map_err(|err| err.to_string())?
}

#[tauri::command]
async fn get_item(state: State<'_, Arc<AppState>>, item_id: String) -> Result<PasteItemDto, String> {
    let st = state.inner().clone();
    tokio::task::spawn_blocking(move || Ok(st.record_to_dto(&st.record(&item_id)?)))
        .await
        .map_err(|e| e.to_string())?
}

fn preview_record(state: &AppState, item_id: &str) -> Result<PasteRecord, String> {
    let id = Uuid::parse_str(item_id).map_err(|e| e.to_string())?;
    state.engine.storage().visible_item(id).map_err(|e| e.to_string())?
        .filter(|(_, space)| !state.overlays.content_hidden()
            && (!state.engine.get_spaces_state().work_safe || *space == SpaceId::Work))
        .map(|(record, _)| record)
        .ok_or_else(|| "Image unavailable".into())
}

#[tauri::command]
async fn file_image_page(
    state: State<'_, Arc<AppState>>,
    item_id: String,
    offset: usize,
    limit: usize,
) -> Result<unisync_core::FileImagePage, String> {
    let st = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        let record = preview_record(&st, &item_id)?;
        let page = st.engine.file_image_page(&record, offset, limit)?;
        preview_record(&st, &item_id)?;
        Ok(page)
    }).await.map_err(|e| e.to_string())?
}

#[tauri::command]
async fn get_image(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    item_id: String,
    cached_only: Option<bool>,
    file_index: Option<usize>,
    badge: Option<bool>,
) -> Result<String, String> {
    let record = preview_record(&state, &item_id)?;
    let kind = match (badge.unwrap_or(false), cached_only.unwrap_or(false), file_index) {
        (true, _, _) => image_preview::Preview::Badge,
        (_, false, _) => image_preview::Preview::Full,
        (_, true, Some(_)) => image_preview::Preview::Tile,
        (_, true, None) => image_preview::Preview::Cached,
    };
    let image = image_preview::load(&state.engine, record, kind, file_index, || {
        let _ = app.emit("unisync://changed", ());
    }).await?;
    preview_record(&state, &item_id)?;
    Ok(image)
}

#[tauri::command]
async fn file_item_action(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    item_id: String,
    action: file_actions::FileAction,
) -> Result<Option<String>, String> {
    let record = state.record(&item_id)?;
    let received = record.origin_device_id != state.engine.local_profile().device_id;
    let is_download = matches!(action, file_actions::FileAction::Download);
    let stage_root = if is_download {
        state
            .data_dir
            .join("staging")
            .join(format!("dl-{}", Uuid::new_v4().simple()))
    } else {
        state.data_dir.join("staging")
    };
    let paths = state
        .engine
        .stage_file_bundle(&record, &stage_root)
        .await
        .map_err(|e| e.to_string())?;
    let open_confirmed = if received
        && !is_download
        && paths.len() == 1
        && file_actions::requires_confirmation(&paths[0])
    {
        let Some(open) = confirm_open_received_file(&app).await? else {
            return Ok(None);
        };
        open
    } else {
        false
    };
    let download_dir = state.effective_download_dir();
    let result = tokio::task::spawn_blocking(move || {
        let res = file_actions::apply(action, &paths, &download_dir, received, open_confirmed);
        if is_download {
            let _ = std::fs::remove_dir_all(&stage_root);
        }
        res
    })
    .await
    .map_err(|e| e.to_string())??;
    if let Some(ref path) = result {
        let mut downloads = lock_unpoisoned(&state.recent_local_downloads);
        if downloads.len() == 64 {
            downloads.pop_front();
        }
        downloads.push_back(PathBuf::from(path));
    }
    let _ = app.emit("unisync://changed", ());
    Ok(result)
}

async fn confirm_open_received_file(app: &AppHandle) -> Result<Option<bool>, String> {
    use tauri_plugin_dialog::{
        DialogExt, MessageDialogButtons, MessageDialogKind, MessageDialogResult,
    };

    let (sender, answer) = tokio::sync::oneshot::channel();
    app.dialog()
        .message("This file came from another device and can run code. Open it only if you trust the sender.")
        .title("Open received file?")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::YesNoCancelCustom(
            "Show in folder".into(), "Open file".into(), "Cancel".into(),
        ))
        .show_with_result(move |choice| {
            let open = match choice {
                MessageDialogResult::Yes => Some(false),
                MessageDialogResult::No => Some(true),
                MessageDialogResult::Custom(label) if label == "Show in folder" => Some(false),
                MessageDialogResult::Custom(label) if label == "Open file" => Some(true),
                _ => None,
            };
            let _ = sender.send(open);
        });
    answer
        .await
        .map_err(|_| "The file confirmation dialog closed.".into())
}

#[tauri::command]
async fn open_link(state: State<'_, Arc<AppState>>, item_id: String) -> Result<(), String> {
    let record = state.record(&item_id)?;
    if record.primary_type != PasteType::Url {
        return Err("This item is not a web link".into());
    }
    let text = record.plain_text_preview().ok_or("No URL is available")?;
    let url = native_security::validate_http_url(&text)?;
    tokio::task::spawn_blocking(move || open_url_in_os(&url))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn open_action_url(url: String) -> Result<(), String> {
    let validated = otp_bridge::validate_entity_action_url(&url)?;
    tokio::task::spawn_blocking(move || open_url_in_os(&validated))
        .await
        .map_err(|e| e.to_string())?
}

// -----------------------------------------------------------------------------
// Tauri Commands — Ephemeral OTP Bridge, Floating Pill & IMAP Watcher
// -----------------------------------------------------------------------------

#[tauri::command]
async fn list_active_otps(state: State<'_, Arc<AppState>>) -> Result<Vec<PasteItemDto>, String> {
    let st = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        let records = collect_visible_active_otps(&st.engine, Some(&st.hud_dismissed_otp_ids));
        Ok(records.iter().map(|r| st.record_to_dto(r)).collect())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn capture_otp(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    input: OtpCaptureInput,
) -> Result<Option<PasteItemDto>, String> {
    let captured = state
        .engine
        .capture_otp(input)
        .await
        .map_err(|e| e.to_string())?;
    let dto = captured.as_ref().map(|r| state.record_to_dto(r));
    if dto.is_some() {
        sync_ambient_hud(&app, state.inner());
        state.request_tray_refresh();
        let _ = app.emit("unisync://changed", ());
    }
    Ok(dto)
}

#[tauri::command]
async fn copy_otp_item(
    state: State<'_, Arc<AppState>>,
    item_id: String,
) -> Result<String, String> {
    let parsed_id = Uuid::parse_str(&item_id).map_err(|e| e.to_string())?;
    let st_write = state.inner().clone();
    copy_otp_item_with(
        &state.engine,
        &state.overlays,
        &state.paste_lock,
        parsed_id,
        move |rec| async move { write_ephemeral_otp_clipboard(&st_write, &rec).await },
    )
    .await
}

#[tauri::command]
async fn consume_otp(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    item_id: String,
    burn: Option<bool>,
) -> Result<bool, String> {
    let id = Uuid::parse_str(&item_id).map_err(|e| e.to_string())?;
    let burn_flag = burn.unwrap_or(false);
    let will_burn = burn_flag || state.engine.otp_config().burn_after_paste;
    let engine_for_lookup = Arc::clone(&state.engine);
    let fallback_codes = tokio::task::spawn_blocking(move || {
        engine_for_lookup
            .storage()
            .get_item(id)
            .ok()
            .flatten()
            .and_then(|r| r.otp_info)
            .map(|o| vec![o.code, o.normalized_code])
            .unwrap_or_default()
    })
    .await
    .unwrap_or_default();

    let changed = state
        .engine
        .consume_otp(id, burn_flag)
        .await
        .map_err(|e| e.to_string())?;

    // Copied text can be kept although burning was asked for, so report what happened.
    let burned = will_burn
        && !state
            .engine
            .storage()
            .get_item(id)
            .map_err(|e| e.to_string())?
            .is_some_and(|record| !record.is_deleted);

    if will_burn {
        clear_tracked_otp_clipboard(state.inner(), id, fallback_codes).await;
    }
    if burned {
        let _ = app.emit(
            "otp-expired",
            OtpExpiredEventDto {
                item_id: id.to_string(),
                is_otp: true,
            },
        );
    }
    sync_otp_pill_visibility(&app, state.inner());
    state.request_tray_refresh();
    let _ = app.emit("unisync://changed", ());
    Ok(if burn_flag { burned } else { changed })
}

#[tauri::command]
async fn dismiss_otp(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    item_id: String,
    suppress_sender: Option<bool>,
) -> Result<bool, String> {
    let id = Uuid::parse_str(&item_id).map_err(|e| e.to_string())?;
    let engine_for_lookup = Arc::clone(&state.engine);
    let fallback_codes = tokio::task::spawn_blocking(move || {
        engine_for_lookup
            .storage()
            .get_item(id)
            .ok()
            .flatten()
            .and_then(|r| r.otp_info)
            .map(|o| vec![o.code, o.normalized_code])
            .unwrap_or_default()
    })
    .await
    .unwrap_or_default();

    let changed = state
        .engine
        .dismiss_otp(id, suppress_sender.unwrap_or(false))
        .await
        .map_err(|e| e.to_string())?;

    clear_tracked_otp_clipboard(state.inner(), id, fallback_codes).await;
    let _ = app.emit(
        "otp-expired",
        OtpExpiredEventDto {
            item_id: id.to_string(),
            is_otp: true,
        },
    );
    sync_otp_pill_visibility(&app, state.inner());
    state.request_tray_refresh();
    let _ = app.emit("unisync://changed", ());
    Ok(changed)
}

#[tauri::command]
async fn paste_otp_item(
    app: AppHandle,
    window: tauri::WebviewWindow,
    state: State<'_, Arc<AppState>>,
    item_id: String,
) -> Result<(), String> {
    let rec_id = Uuid::parse_str(&item_id).map_err(|e| e.to_string())?;
    let st_write = state.inner().clone();
    let app_paste = app.clone();
    let st_paste = state.inner().clone();

    let source = window.label().to_string();
    let target = paste_target::select(&app, &state, Some(&source));

    // Acquire `paste_lock` FIRST, validate live OTP eligibility INSIDE `paste_lock`, write
    // ephemerally to the OS clipboard, simulate paste, and record the 350ms paste grace window
    // BEFORE releasing `paste_lock` (and before calling `consume_otp` which may trigger immediate
    // `Delete` when `burn_after_paste` is enabled).
    let (fallback_codes, burn) =
        execute_paste_otp_critical_section(
            &state.engine,
            &state.overlays,
            &state.paste_lock,
            &state.otp_paste_grace_until,
            OTP_PASTE_GRACE_PERIOD,
            rec_id,
            move |rec| async move { write_ephemeral_otp_clipboard(&st_write, &rec).await },
            move || async move {
                paste_target::send(&app_paste, &st_paste, Some(&source), target).await
            },
        )
        .await?;

    if burn {
        let st_clear = state.inner().clone();
        let app_clear = app.clone();
        // Give the target app the full 350ms grace window to finish reading the clipboard after
        // Ctrl+V/Cmd+V before wiping the ephemeral clipboard value; deletion/burn events on the
        // event pump also honor `otp_paste_grace_until` so they cannot race ahead and clear early.
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(OTP_PASTE_GRACE_PERIOD).await;
            clear_tracked_otp_clipboard(&st_clear, rec_id, fallback_codes).await;
            let _ = app_clear.emit(
                "otp-expired",
                OtpExpiredEventDto {
                    item_id: rec_id.to_string(),
                    is_otp: true,
                },
            );
            sync_otp_pill_visibility(&app_clear, &st_clear);
            st_clear.request_tray_refresh();
        });
    }

    // Route through `sync_ambient_hud` (never unconditional hide) so remaining secondary OTPs,
    // active Paste Stack, and pending Team Arrival Blades stay visible.
    sync_ambient_hud(&app, state.inner());
    state.request_tray_refresh();
    let _ = app.emit("unisync://changed", ());
    Ok(())
}

#[tauri::command]
fn get_otp_config(state: State<'_, Arc<AppState>>) -> OtpConfig {
    state.engine.otp_config()
}

#[tauri::command]
fn validate_otp_regex(pattern: String) -> Result<(), String> {
    unisync_core::validate_otp_regex(&pattern)
}

#[tauri::command]
async fn set_otp_config(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    config: OtpConfig,
) -> Result<OtpConfig, String> {
    let updated = state
        .engine
        .set_otp_config(config)
        .map_err(|e| e.to_string())?;
    let st_for_sync = state.inner().clone();
    let updated_for_sync = updated.clone();
    let saved_imap = tokio::task::spawn_blocking(move || {
        reconcile_hud_dismissed_otps_after_config_update(
            &st_for_sync.engine,
            &st_for_sync.hud_dismissed_otp_ids,
            &updated_for_sync,
        );
        sync_windows_notification_watcher(&st_for_sync);
        if updated_for_sync.enabled {
            otp_bridge::load_sealed_imap_config(&st_for_sync.data_dir)
                .ok()
                .flatten()
        } else {
            None
        }
    })
    .await
    .map_err(|e| e.to_string())?;

    if !updated.enabled {
        state.engine.stop_imap_watcher();
        state.imap_running.store(false, Ordering::Relaxed);
    } else if let Some(saved_imap) = saved_imap {
        if saved_imap.enabled && !state.imap_running.load(Ordering::Relaxed) {
            match state.engine.start_imap_watcher(saved_imap) {
                Ok(()) => {
                    state.imap_running.store(true, Ordering::Relaxed);
                    *lock_unpoisoned(&state.imap_last_error) = None;
                }
                Err(err) => {
                    state.imap_running.store(false, Ordering::Relaxed);
                    *lock_unpoisoned(&state.imap_last_error) = Some(err.to_string());
                }
            }
        }
    }
    // Route through `sync_ambient_hud` (never unconditional hide) so disabling OTP removes only
    // the OTP satellite while preserving active Paste Stack and pending Team Arrival Blades.
    sync_ambient_hud(&app, state.inner());
    let _ = app.emit("otp-config-changed", &updated);
    state.request_tray_refresh();
    let _ = app.emit("unisync://changed", ());
    Ok(updated)
}

#[tauri::command]
async fn test_imap_otp(
    state: State<'_, Arc<AppState>>,
    config: otp_bridge::ImapOtpConfigInput,
) -> Result<ImapTestResult, String> {
    let data_dir = state.data_dir.clone();
    let existing = tokio::task::spawn_blocking(move || {
        otp_bridge::load_sealed_imap_config(&data_dir).ok().flatten()
    })
    .await
    .map_err(|e| e.to_string())?;
    let existing = existing.map(zeroize::Zeroizing::new);
    let merged = zeroize::Zeroizing::new(otp_bridge::merge_imap_input(config, existing.as_deref()));
    test_imap_connection(&merged)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn configure_imap_otp(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    config: otp_bridge::ImapOtpConfigInput,
) -> Result<otp_bridge::ImapOtpSummaryDto, String> {
    let data_dir_for_load = state.data_dir.clone();
    let existing = tokio::task::spawn_blocking(move || {
        otp_bridge::load_sealed_imap_config(&data_dir_for_load)
            .ok()
            .flatten()
    })
    .await
    .map_err(|e| e.to_string())?;
    let clear_password = config.clear_password;
    let existing = existing.map(zeroize::Zeroizing::new);
    let merged = zeroize::Zeroizing::new(otp_bridge::merge_imap_input(config, existing.as_deref()));

    if merged.enabled {
        merged.validate().map_err(|e| e.to_string())?;
        let data_dir = state.data_dir.clone();
        let cfg_save = merged.clone();
        tokio::task::spawn_blocking(move || otp_bridge::save_sealed_imap_config(&data_dir, &cfg_save))
            .await
            .map_err(|e| e.to_string())??;
        if state.engine.otp_config().enabled {
            state
                .engine
                .start_imap_watcher((*merged).clone())
                .map_err(|e| e.to_string())?;
            state.imap_running.store(true, Ordering::Relaxed);
            *lock_unpoisoned(&state.imap_last_error) = None;
        } else {
            state.engine.stop_imap_watcher();
            state.imap_running.store(false, Ordering::Relaxed);
            *lock_unpoisoned(&state.imap_last_error) =
                Some("Enable smart OTP sync above to start the IMAP watcher.".into());
        }
    } else {
        state.engine.stop_imap_watcher();
        state.imap_running.store(false, Ordering::Relaxed);
        *lock_unpoisoned(&state.imap_last_error) = None;
        let data_dir = state.data_dir.clone();
        let cfg_save = merged.clone();
        tokio::task::spawn_blocking(move || {
            if clear_password && cfg_save.host.is_empty() && cfg_save.username.is_empty() {
                otp_bridge::delete_sealed_imap_config(&data_dir)
            } else {
                otp_bridge::save_sealed_imap_config(&data_dir, &cfg_save)
            }
        })
        .await
        .map_err(|e| e.to_string())??;
    }

    let watcher = state.engine.imap_watcher_status();
    let summary = otp_bridge::ImapOtpSummaryDto::from_config(
        &merged,
        watcher.running,
        watcher.last_error.map(str::to_owned)
            .or_else(|| lock_unpoisoned(&state.imap_last_error).clone()),
    );
    let _ = app.emit("unisync://changed", ());
    Ok(summary)
}

#[tauri::command]
async fn get_otp_capture_status(
    state: State<'_, Arc<AppState>>,
) -> Result<OtpCaptureStatusDto, String> {
    let st = state.inner().clone();
    tokio::task::spawn_blocking(move || build_otp_capture_status(&st))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn request_notification_access(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<OtpCaptureStatusDto, String> {
    let st = state.inner().clone();
    let status = tokio::task::spawn_blocking(move || {
        #[cfg(windows)]
        {
            let report = win_request_notification_access();
            *lock_unpoisoned(&st.notification_status) = report;
            sync_windows_notification_watcher(&st);
        }
        #[cfg(target_os = "macos")]
        {
            if check_messages_access() == MessagesAccessStatus::NeedsFullDiskAccess {
                let _ = std::process::Command::new("open")
                    .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles")
                    .spawn();
            }
            sync_windows_notification_watcher(&st);
        }
        build_otp_capture_status(&st)
    })
    .await
    .map_err(|e| e.to_string())?;
    let _ = app.emit("unisync://changed", ());
    Ok(status)
}

#[tauri::command]
async fn register_browser_native_host(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    chrome_extension_ids: Option<Vec<String>>,
) -> Result<otp_bridge::NativeHostRegistrationDto, String> {
    let st = state.inner().clone();
    let binary = otp_bridge::verify_native_host(&st.data_dir).await?;
    let result = tokio::task::spawn_blocking(move || {
        register_browser_native_host_transactional(
            &st.prefs,
            &st.prefs_writer,
            &st.data_dir,
            chrome_extension_ids,
            move |dir, ids| otp_bridge::register_browser_native_host(dir, ids, &binary),
        )
    })
    .await
    .map_err(|e| e.to_string())??;

    let _ = app.emit("unisync://changed", ());
    Ok(result)
}

#[tauri::command]
async fn hide_otp_pill(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    item_id: Option<String>,
) -> Result<(), String> {
    let parsed_id = match item_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(Uuid::parse_str(raw).map_err(|e| e.to_string())?),
        None => None,
    };
    let st = state.inner().clone();
    let _ = tokio::task::spawn_blocking(move || {
        dismiss_otp_from_hud(&st.engine, &st.hud_dismissed_otp_ids, parsed_id);
    })
    .await;
    sync_ambient_hud(&app, state.inner());
    Ok(())
}

#[tauri::command]
async fn paste_item(
    app: AppHandle,
    window: tauri::WebviewWindow,
    state: State<'_, Arc<AppState>>,
    item_id: String,
    plain_text_only: bool,
    auto_paste: bool,
    promote: Option<bool>,
) -> Result<Option<PasteItemDto>, String> {
    state.overlays.require_visible_content()?;
    let source = window.label();
    let target = auto_paste
        .then(|| paste_target::select(&app, &state, Some(source)))
        .flatten();
    let st_rec = state.inner().clone();
    let rec = tokio::task::spawn_blocking(move || st_rec.record(&item_id))
        .await
        .map_err(|e| e.to_string())??;
    let rec_id = rec.id;

    {
        let _paste = state.paste_lock.lock().await;
        state.overlays.require_visible_content()?;
        state.write_to_os_clipboard(rec, plain_text_only).await?;

        if auto_paste {
            paste_target::send(&app, &state, Some(source), target).await?;
        }
    }

    let promoted_dto = if promote.unwrap_or(true) {
        match state.engine.promote_item(rec_id).await {
            Ok(Some(promoted)) => {
                let st_dto = state.inner().clone();
                tokio::task::spawn_blocking(move || st_dto.record_to_dto(&promoted))
                    .await
                    .ok()
            }
            Ok(None) => None,
            Err(err) => {
                warn!(
                    item_id = %rec_id,
                    error = %err,
                    "failed to promote re-copied clipboard item"
                );
                None
            }
        }
    } else {
        None
    };

    Ok(promoted_dto)
}

fn plain_clipboard_record(device: DeviceId, value: String) -> PasteRecord {
    let stamp = HlcTimestamp::zero(device);
    let size = value.len() as u64;
    // Use the platform bridge so clipboard writes carry UniSync's origin marker.
    PasteRecord {
        id: Uuid::now_v7(),
        origin_device_id: device,
        created_hlc: stamp,
        updated_hlc: stamp,
        copied_hlc: None,
        primary_type: PasteType::Text,
        content_hash: [0; 32],
        representations: vec![PasteRepresentation {
            rep_type: PasteType::Text,
            mime_type: "text/plain; charset=utf-8".into(),
            inline_data: Some(value.into_bytes()),
            blob_ref: None,
            size_bytes: size,
        }],
        source_app_id: None,
        source_app_name: None,
        is_code_snippet: false,
        code_language: None,
        color_info: None,
        is_pinned: false,
        is_deleted: false,
        tags: Vec::new(),
        ocr_text: None,
        url_title: None,
        total_size_bytes: size,
        expires_at_ms: None,
        relay_seen: Vec::new(),
        otp_info: None,
    }
}

#[tauri::command]
async fn copy_value(
    state: State<'_, Arc<AppState>>,
    value: String,
    promote_item_id: Option<String>,
) -> Result<Option<PasteItemDto>, String> {
    state.overlays.require_visible_content()?;
    let device = state.engine.device_id();
    let record = plain_clipboard_record(device, value);
    {
        let _paste = state.paste_lock.lock().await;
        state.overlays.require_visible_content()?;
        state.write_to_os_clipboard(record, true).await?;
    }
    if let Some(item_id) = promote_item_id {
        if let Ok(uuid) = Uuid::parse_str(&item_id) {
            if let Ok(Some(promoted)) = state.engine.promote_item(uuid).await {
                return Ok(Some(state.record_to_dto(&promoted)));
            }
        }
    }
    Ok(None)
}

#[tauri::command]
async fn copy_image_bytes(
    state: State<'_, Arc<AppState>>,
    image_base64: String,
    mime_type: Option<String>,
) -> Result<(), String> {
    let payload = tokio::task::spawn_blocking(move || {
        image_viewer_tools::decode_and_validate_image_payload(&image_base64, mime_type.as_deref())
    })
    .await
    .map_err(|e| format!("Failed to decode image payload: {e}"))??;

    let _paste = state.paste_lock.lock().await;
    let device = state.engine.device_id();
    // Write strictly to the local OS clipboard with UniSync's origin marker + self-write
    // suppression; never store a blob, mutate history DB, or upload/sync.
    let record = image_viewer_tools::build_local_image_clipboard_record(device, payload);
    state.write_to_os_clipboard(record, false).await
}

/// Retired legacy `920ms` sleep loop (`CD-07`): loads selected items into `PasteStackState`
/// (FIFO, armed) and triggers the first item cleanly with zero blocking sleep loops.
#[tauri::command]
async fn paste_sequential(
    app: AppHandle,
    window: tauri::WebviewWindow,
    state: State<'_, Arc<AppState>>,
    item_ids: Vec<String>,
    plain_text_only: bool,
) -> Result<(), String> {
    v5_commands::stack::paste_sequential_via_stack(
        &app,
        state.inner(),
        item_ids,
        plain_text_only,
        window.label(),
    )
    .await
}

fn remember_local_selection(state: &AppState, path: &Path) {
    #[cfg(windows)]
    let mapped_path = strip_windows_verbatim_prefix(path);
    #[cfg(windows)]
    let path = mapped_path.as_path();
    if path.is_absolute() && !native_security::is_unc_or_scheme_path(&path.to_string_lossy()) {
        lock_unpoisoned(&state.local_path_selections).insert(path.to_path_buf());
    }
}

fn register_dropped_local_selections(app: &AppHandle, paths: &[PathBuf]) {
    if let Some(state) = app.try_state::<Arc<AppState>>() {
        for path in paths {
            remember_local_selection(&state, path);
        }
    }
}

fn chosen_local_path(window: &tauri::WebviewWindow, raw: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(raw);
    if native_security::is_unc_or_scheme_path(raw) || !path.is_absolute() {
        return Err("Choose a local file or folder.".into());
    }
    let state = window.state::<Arc<AppState>>();
    let chosen = window.label() == overlay_windows::MAIN_WINDOW_LABEL
        && lock_unpoisoned(&state.local_path_selections).contains(&path);
    if !chosen {
        return Err("Select the file or folder again in UniSync's file picker or drag it into the app.".into());
    }
    Ok(path)
}

fn forget_local_selections(state: &AppState, paths: &[PathBuf]) {
    let mut selections = lock_unpoisoned(&state.local_path_selections);
    for path in paths {
        selections.remove(path);
    }
}

#[tauri::command]
async fn stage_team_files(
    window: tauri::WebviewWindow,
    state: State<'_, Arc<AppState>>,
    paths: Vec<String>,
) -> Result<Vec<PasteItemDto>, String> {
    if paths.is_empty() || paths.len() > unisync_protocol::MAX_TEAM_DISPATCH_ITEMS {
        return Err("Choose at least one file within the sharing limit.".into());
    }
    let paths = tokio::task::spawn_blocking(move || -> Result<Vec<PathBuf>, String> {
        let paths = paths
            .iter()
            .map(|path| chosen_local_path(&window, path))
            .collect::<Result<Vec<_>, _>>()?;
        let mut unique = std::collections::HashSet::new();
        for path in &paths {
            if !path.is_absolute() || !path.exists() || !unique.insert(path) {
                return Err("Choose available files or folders only once.".into());
            }
        }
        Ok(paths)
    })
    .await
    .map_err(|e| e.to_string())??;
    let mut items = Vec::with_capacity(paths.len());
    for path in &paths {
        let record = state.engine.stage_team_file(path.clone()).await
            .map_err(|_| "Could not prepare this file. Check access and try again.")?
            .ok_or("File unavailable or already added. Select it from your clipboard.")?;
        items.push(state.record_to_dto(&record));
    }
    forget_local_selections(&state, &paths);
    Ok(items)
}

#[tauri::command]
async fn capture_dropped_files(
    window: tauri::WebviewWindow,
    state: State<'_, Arc<AppState>>,
    paths: Vec<String>,
) -> Result<usize, String> {
    let pb: Vec<PathBuf> = paths
        .iter()
        .map(|path| chosen_local_path(&window, path))
        .collect::<Result<_, _>>()?;
    let probe = ClipboardProbe {
        source_app_name: Some("Drag & Drop".into()),
        ..Default::default()
    };
    let captured = state
        .engine
        .capture_manual_files(pb.clone(), &probe)
        .await
        .map_err(|e| e.to_string())?;
    let count = captured
        .as_ref()
        .map(|rec| {
            let manifest_len = rec
                .representations
                .iter()
                .find_map(|r| r.blob_ref.as_ref())
                .map(|b| b.file_manifest.len())
                .unwrap_or(0);
            manifest_len.max(1)
        })
        .unwrap_or(0);
    forget_local_selections(&state, &pb);
    Ok(count)
}

#[tauri::command]
async fn delete_item(
    state: State<'_, Arc<AppState>>,
    item_id: String,
    local_only: Option<bool>,
) -> Result<bool, String> {
    let id = Uuid::parse_str(&item_id).map_err(|e| e.to_string())?;
    let local = local_only.unwrap_or_else(|| read_unpoisoned(&state.prefs).local_only_delete);
    state
        .engine
        .delete_item(id, local)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn restore_item(state: State<'_, Arc<AppState>>, item_id: String) -> Result<bool, String> {
    let id = Uuid::parse_str(&item_id).map_err(|e| e.to_string())?;
    state
        .engine
        .restore_item(id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn set_pinned(
    state: State<'_, Arc<AppState>>,
    item_id: String,
    pinned: bool,
) -> Result<bool, String> {
    let id = Uuid::parse_str(&item_id).map_err(|e| e.to_string())?;
    state
        .engine
        .set_pinned(id, pinned)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn set_tags(
    state: State<'_, Arc<AppState>>,
    item_id: String,
    tags: Vec<String>,
) -> Result<bool, String> {
    let id = Uuid::parse_str(&item_id).map_err(|e| e.to_string())?;
    state
        .engine
        .set_tags(id, tags)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn edit_text(
    state: State<'_, Arc<AppState>>,
    item_id: String,
    new_text: String,
    new_html: Option<String>,
) -> Result<bool, String> {
    let id = Uuid::parse_str(&item_id).map_err(|e| e.to_string())?;
    let _edit_guard = state.text_edit_lock.lock().await;
    state
        .engine
        .edit_text(id, new_text, new_html)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn run_ocr(
    state: State<'_, Arc<AppState>>,
    item_id: String,
    thorough: Option<bool>,
) -> Result<String, String> {
    let rec = state.record(&item_id)?;
    let id = rec.id;
    let thorough = thorough.unwrap_or_default();
    if let Some(text) = rec.ocr_text.as_ref().filter(|_| !thorough) {
        return Ok(text.clone());
    }
    let bref = rec
        .representations
        .iter()
        .find(|r| r.rep_type == PasteType::Image)
        .and_then(|r| r.blob_ref.as_ref())
        .ok_or_else(|| "no image blob on item".to_string())?;
    let bytes = state
        .engine
        .pull_remote_blob(
            id,
            bref.blob_hash,
            bref.total_size_bytes,
            Some(rec.origin_device_id),
        )
        .await
        .map_err(|e| e.to_string())?;

    let text = image_viewer_tools::run_local_ocr_on_bytes(bytes, thorough).await?;
    if !text.is_empty() {
        let _ = state.engine.set_ocr_text(id, text.clone()).await;
    }
    Ok(text)
}

#[tauri::command]
async fn run_ocr_image_bytes(
    image_base64: String,
    thorough: Option<bool>,
) -> Result<String, String> {
    let payload = tokio::task::spawn_blocking(move || {
        image_viewer_tools::decode_and_validate_image_payload(&image_base64, None)
    })
    .await
    .map_err(|e| format!("Failed to decode image payload: {e}"))??;

    // Runs strictly local platform OCR without mutating history records or touching the network.
    image_viewer_tools::run_local_ocr_on_bytes(payload.bytes, thorough.unwrap_or_default()).await
}

// -----------------------------------------------------------------------------
// Tauri Commands — Pairing & Device Circle
// -----------------------------------------------------------------------------

#[tauri::command]
async fn start_pairing_acceptor(
    state: State<'_, Arc<AppState>>,
    mode: String,
) -> Result<PairingOfferDto, String> {
    let (pm, ttl_secs) = match mode.as_str() {
        "QrSecret" => (PairingMode::QrSecret, DEFAULT_QR_PAIRING_TTL_SECS),
        _ => (PairingMode::Pin6, DEFAULT_PIN_PAIRING_TTL_SECS),
    };
    let offer = state
        .engine
        .offer_pairing(pm, ttl_secs)
        .map_err(|e| e.to_string())?;
    let prof = state.engine.local_profile();
    let best_addr = prof
        .endpoints
        .first()
        .and_then(|e| {
            e.ip.parse::<IpAddr>()
                .ok()
                .map(|ip| SocketAddr::new(ip, e.port).to_string())
        })
        .unwrap_or_else(|| state.engine.local_quic_addr().to_string());
    Ok(PairingOfferDto {
        mode,
        pin6: offer.pin6,
        qr_uri: offer.qr_uri,
        expires_at_ms: offer.expires_at_ms,
        listen_addr: best_addr,
    })
}

#[tauri::command]
fn cancel_pairing_acceptor(state: State<'_, Arc<AppState>>, mode: Option<String>) {
    let pm = match mode.as_deref() {
        Some("QrSecret") => Some(PairingMode::QrSecret),
        Some("Pin6") => Some(PairingMode::Pin6),
        _ => None,
    };
    state.engine.cancel_pairing_acceptor(pm);
}

#[tauri::command]
fn reset_pairing_lockout(state: State<'_, Arc<AppState>>) {
    state.engine.reset_pairing_lockout();
}

#[tauri::command]
async fn pair_with_pin(
    state: State<'_, Arc<AppState>>,
    addr: String,
    pin: String,
    replace_circle: Option<bool>,
    circle: Option<String>,
) -> Result<String, String> {
    let trimmed = addr.trim();
    let fallback_iroh = state
        .engine
        .discovered_peers()
        .into_iter()
        .find(|peer| {
            peer.iroh_node_id.as_deref() == Some(trimmed)
                || peer.endpoints.iter().any(|endpoint| {
                    format_socket(&endpoint.ip, endpoint.port).as_deref() == Some(trimmed)
                })
        })
        .and_then(|peer| peer.iroh_node_id);
    let peer = state
        .engine
        .join_with_pin(
            trimmed,
            pin.trim(),
            fallback_iroh.as_deref(),
            unisync_core::JoinConsent {
                replace_circle: replace_circle.unwrap_or_default(),
                circle,
            },
        )
        .await
        .map_err(|e| e.to_string())?;
    Ok(peer.device_name)
}

#[tauri::command]
async fn pair_with_qr_uri(
    state: State<'_, Arc<AppState>>,
    uri: String,
    replace_circle: Option<bool>,
    circle: Option<String>,
) -> Result<String, String> {
    let peer = state
        .engine
        .join_with_qr_uri(
            uri.trim(),
            unisync_core::JoinConsent {
                replace_circle: replace_circle.unwrap_or_default(),
                circle,
            },
        )
        .await
        .map_err(|e| e.to_string())?;
    Ok(peer.device_name)
}

/// What joining would do, for the confirmation shown before it. `uri` is absent for a PIN.
#[tauri::command]
fn pairing_join_details(
    state: State<'_, Arc<AppState>>,
    uri: Option<String>,
) -> Result<unisync_core::PairingJoinDetails, String> {
    state
        .engine
        .pairing_join_details(uri.as_deref().map(str::trim))
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_discovered_peers(
    state: State<'_, Arc<AppState>>,
    refresh: Option<bool>,
) -> Result<Vec<DiscoveredPeerDto>, String> {
    if refresh.unwrap_or(false) {
        state.engine.refresh_connectivity();
        if state.engine.mdns_enabled() {
            tokio::time::sleep(std::time::Duration::from_millis(350)).await;
        }
    }
    let mut peers: Vec<DiscoveredPeerDto> = live_presence(&state.engine)
        .await
        .nearby_unpaired
        .into_iter()
        .map(|peer| DiscoveredPeerDto {
            device_id: peer.device_id,
            device_name: peer.device_name,
            platform: peer.platform,
            addr: peer.addr,
            iroh_node_id: peer.iroh_node_id,
            supports_nearby_pairing: peer.supports_nearby_pairing,
        })
        .collect();
    peers.sort_by(|a, b| {
        b.supports_nearby_pairing
            .cmp(&a.supports_nearby_pairing)
            .then_with(|| a.device_name.to_lowercase().cmp(&b.device_name.to_lowercase()))
            .then_with(|| a.device_id.cmp(&b.device_id))
    });
    Ok(peers)
}

#[tauri::command]
async fn sync_clip_to_peer(
    state: State<'_, Arc<AppState>>,
    item_id: Uuid,
    device_id: String,
) -> Result<bool, String> {
    let id = DeviceId::from_hex(&device_id).map_err(|e| e.to_string())?;
    state
        .engine
        .sync_clip_to_peer(item_id, id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn request_nearby_pairing(
    state: State<'_, Arc<AppState>>,
    device_id: String,
) -> Result<String, String> {
    let id = DeviceId::from_hex(&device_id).map_err(|e| e.to_string())?;
    state.engine.request_nearby_pairing(id).await
        .map(|peer| peer.device_name)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn respond_to_nearby_pairing(
    state: State<'_, Arc<AppState>>,
    request_id: Uuid,
    approve: bool,
) -> Result<(), String> {
    state.engine.respond_to_nearby_pairing(request_id, approve).map_err(|e| e.to_string())
}

#[tauri::command]
async fn revoke_device(
    state: State<'_, Arc<AppState>>,
    device_id: String,
    reason: String,
) -> Result<(), String> {
    let id = DeviceId::from_hex(&device_id).map_err(|e| e.to_string())?;
    state
        .engine
        .revoke_device(id, reason)
        .await
        .map_err(|e| e.to_string())
}

// -----------------------------------------------------------------------------
// Tauri Commands — Direct Any-Size File & Folder Transfers
// -----------------------------------------------------------------------------

#[tauri::command]
async fn list_transfers(state: State<'_, Arc<AppState>>) -> Result<Vec<FileTransferDto>, String> {
    Ok(state
        .engine
        .list_transfers()
        .iter()
        .map(FileTransferDto::from)
        .collect())
}

#[derive(Serialize)]
struct RecipientOffer {
    peer_device_id: String,
    error: Option<String>,
}

#[tauri::command]
async fn send_files(
    window: tauri::WebviewWindow,
    state: State<'_, Arc<AppState>>,
    peer_ids: Vec<String>,
    paths: Vec<String>,
    note: Option<String>,
) -> Result<Vec<RecipientOffer>, String> {
    let ids: Vec<DeviceId> = peer_ids
        .into_iter()
        .map(|s| DeviceId::from_hex(&s))
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    let pbs: Vec<PathBuf> = paths
        .iter()
        .map(|path| chosen_local_path(&window, path))
        .collect::<Result<_, _>>()?;
    let offers: Vec<_> = state
        .engine
        .send_files_with_results(ids, pbs.clone(), note)
        .await
        .into_iter()
        .map(|(id, result)| RecipientOffer {
            peer_device_id: id.to_hex(),
            error: result.err().map(|error| error.to_string()),
        })
        .collect();
    if !offers.is_empty() && offers.iter().all(|offer| offer.error.is_none()) {
        forget_local_selections(&state, &pbs);
    }
    Ok(offers)
}

#[tauri::command]
async fn accept_transfer(
    window: tauri::WebviewWindow,
    state: State<'_, Arc<AppState>>,
    transfer_id: String,
    save_dir: Option<String>,
) -> Result<(), String> {
    let id = Uuid::parse_str(&transfer_id).map_err(|e| e.to_string())?;
    let override_dir = save_dir
        .filter(|s| !s.trim().is_empty())
        .map(|path| chosen_local_path(&window, &path))
        .transpose()?;
    state
        .engine
        .accept_transfer(id, override_dir.clone())
        .await
        .map_err(|e| e.to_string())?;
    if let Some(path) = override_dir {
        forget_local_selections(&state, &[path]);
    }
    Ok(())
}

#[tauri::command]
async fn decline_transfer(
    state: State<'_, Arc<AppState>>,
    transfer_id: String,
    reason: Option<String>,
) -> Result<(), String> {
    let id = Uuid::parse_str(&transfer_id).map_err(|e| e.to_string())?;
    state
        .engine
        .decline_transfer(id, reason)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cancel_transfer(
    state: State<'_, Arc<AppState>>,
    transfer_id: String,
    reason: Option<String>,
) -> Result<(), String> {
    let id = Uuid::parse_str(&transfer_id).map_err(|e| e.to_string())?;
    state
        .engine
        .cancel_transfer(id, reason)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn clear_finished_transfers(app: AppHandle, state: State<'_, Arc<AppState>>) {
    state.engine.clear_finished_transfers();
    let _ = app.emit("unisync://changed", ());
}

async fn apply_capture_enabled(
    app: &AppHandle,
    state: &Arc<AppState>,
    enabled: bool,
) -> Result<(), String> {
    let st = Arc::clone(state);
    tokio::task::spawn_blocking(move || {
        mutate_privacy_prefs_transactional(
            &st.prefs,
            &st.prefs_writer,
            &st.data_dir,
            |prefs| {
                prefs.capture_enabled = enabled && prefs.setup_completed;
            },
            |policy| {
                st.apply_privacy_to_services(policy.clone());
            },
        )
    })
    .await
    .map_err(|e| e.to_string())??;
    refresh_tray(app, state).await;
    let _ = app.emit("unisync://changed", ());
    Ok(())
}

async fn apply_automatic_clipboard_sync(
    app: &AppHandle,
    state: &Arc<AppState>,
    enabled: bool,
) -> Result<(), String> {
    let st = Arc::clone(state);
    tokio::task::spawn_blocking(move || {
        remote_host::transition_auto_sync(
            &st.prefs,
            &st.prefs_writer,
            &st.data_dir,
            &st.auto_sync,
            enabled,
        )
        .map(|_| ())
        .map_err(|err| err.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;
    refresh_tray(app, state).await;
    let _ = app.emit("unisync://changed", ());
    Ok(())
}

#[tauri::command]
async fn set_transfer_prefs(
    app: AppHandle,
    window: tauri::WebviewWindow,
    state: State<'_, Arc<AppState>>,
    auto_accept_files: bool,
    download_dir: String,
) -> Result<(), String> {
    let clean = download_dir.trim().to_string();
    if !clean.is_empty() && native_security::is_unc_or_scheme_path(&clean) {
        return Err("Download folder must be a local path".into());
    }
    let dir_opt = if clean.is_empty() {
        None
    } else {
        let path = PathBuf::from(&clean);
        if path == state.effective_download_dir() {
            Some(path)
        } else {
            Some(chosen_local_path(&window, &clean)?)
        }
    };
    let clean_pref = if clean.is_empty() { None } else { Some(clean) };
    state
        .inner()
        .mutate_prefs_async(move |prefs| {
            prefs.auto_accept_files = auto_accept_files;
            prefs.download_dir = clean_pref;
        })
        .await?;
    if let Some(path) = &dir_opt {
        forget_local_selections(&state, std::slice::from_ref(path));
    }
    state.engine.set_transfer_config(auto_accept_files, dir_opt);
    let _ = app.emit("unisync://changed", ());
    Ok(())
}

async fn open_managed_local_path(
    app: AppHandle,
    state: Arc<AppState>,
    path: String,
    reveal_parent: bool,
) -> Result<(), String> {
    let validated = tokio::task::spawn_blocking(move || {
        let trimmed = path.trim();
        let effective_dl = state.effective_download_dir();
        if !native_security::is_unc_or_scheme_path(trimmed)
            && Path::new(trimmed) == effective_dl
            && !effective_dl.exists()
        {
            let _ = std::fs::create_dir_all(&effective_dl);
        }
        let (roots, exact) = state.allowed_local_roots();
        let validated = native_security::validate_local_path_in_roots(trimmed, &roots, &exact)?;
        if !reveal_parent && validated.is_file() {
            let received = state.engine.list_transfers().iter().any(|transfer| {
                transfer.direction == TransferDirection::Incoming
                    && transfer
                        .saved_paths
                        .iter()
                        .any(|saved| saved == &validated || saved == Path::new(trimmed))
            });
            if received {
                file_actions::mark_received(&validated)
                    .map_err(|err| format!("Could not mark received file: {err}"))?;
            }
        }
        Ok::<_, String>(validated)
    })
    .await
    .map_err(|err| err.to_string())??;
    let mut reveal = reveal_parent;
    if !reveal && file_actions::requires_confirmation(&validated) {
        let Some(open) = confirm_open_received_file(&app).await? else {
            return Ok(());
        };
        reveal = !open;
    }
    tokio::task::spawn_blocking(move || open_in_os(&validated, reveal))
        .await
        .map_err(|err| err.to_string())?
}

#[tauri::command]
async fn reveal_path(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    path: String,
) -> Result<(), String> {
    open_managed_local_path(app, state.inner().clone(), path, true).await
}

#[tauri::command]
async fn open_path(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    path: String,
) -> Result<(), String> {
    open_managed_local_path(app, state.inner().clone(), path, false).await
}

// -----------------------------------------------------------------------------
// Tauri Commands — Sparkle Self-Update
// -----------------------------------------------------------------------------

#[tauri::command]
async fn check_for_updates(
    feed_url_override: Option<String>,
    interactive_native: bool,
) -> Result<UpdateCheckDto, String> {
    let feed_url = effective_update_feed_url(feed_url_override);

    let current = env!("CARGO_PKG_VERSION");

    #[cfg(target_os = "macos")]
    if interactive_native
        && feed_url == default_feed_url()
        && is_native_sparkle_available()
        && check_native_sparkle_updates()
    {
        return Ok(UpdateCheckDto {
            current_version: current.to_string(),
            latest_version: current.to_string(),
            update_available: false,
            feed_url,
            backend: sparkle_backend_label(),
            native_sparkle_active: true,
            signature_verification_ready: true,
            release_notes: None,
            pub_date: None,
            download_url: None,
            download_size_bytes: None,
            ed_signature: None,
        });
    }
    #[cfg(not(target_os = "macos"))]
    let _ = interactive_native;

    let target = UpdateTarget::current();
    let pub_key = pinned_sparkle_public_key();
    let res = check_sparkle_appcast(&feed_url, current, &target, pub_key)
        .await
        .map_err(|e| e.to_string())?;

    Ok(UpdateCheckDto {
        current_version: res.current_version,
        latest_version: res.latest_version,
        update_available: res.update_available,
        feed_url: res.feed_url,
        backend: sparkle_backend_label(),
        native_sparkle_active: false,
        signature_verification_ready: res.signature_verification_ready,
        release_notes: res.release_notes,
        pub_date: res.pub_date,
        download_url: res.download_url,
        download_size_bytes: res.download_size_bytes,
        ed_signature: res.ed_signature,
    })
}

#[tauri::command]
async fn download_and_install_update(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    feed_url_override: Option<String>,
) -> Result<String, String> {
    if state.quit_requested.load(Ordering::Acquire) {
        return Err("UniSync is shutting down.".into());
    }
    let _install_guard = state
        .update_install_lock
        .clone()
        .try_lock_owned()
        .map_err(|_| "An update is already in progress.".to_string())?;

    let feed_url = effective_update_feed_url(feed_url_override);
    #[cfg(target_os = "macos")]
    if feed_url == default_feed_url()
        && is_native_sparkle_available()
        && check_native_sparkle_updates()
    {
        return Ok("Opened Software Update".into());
    }

    let pub_key = pinned_sparkle_public_key().ok_or_else(|| {
        "Automatic updates require an official release build. Download the latest release from GitHub.".to_string()
    })?;

    let current = env!("CARGO_PKG_VERSION");
    let target = UpdateTarget::current();
    let check = check_sparkle_appcast(&feed_url, current, &target, Some(pub_key))
        .await
        .map_err(|e| e.to_string())?;
    if !check.update_available {
        return Ok(format!("UniSync v{current} is already up to date"));
    }

    let updates_dir = state.data_dir.join("updates");
    let emit_app = app.clone();
    let downloaded =
        download_and_verify_update(&check, pub_key, &updates_dir, move |done, total| {
            let _ = emit_app.emit(
                "unisync://update-progress",
                UpdateProgressDto {
                    downloaded_bytes: done,
                    total_bytes: total,
                    stage: "downloading".into(),
                },
            );
        })
        .await
        .map_err(|e| e.to_string())?;

    let _ = app.emit(
        "unisync://update-progress",
        UpdateProgressDto {
            downloaded_bytes: downloaded.size_bytes,
            total_bytes: downloaded.size_bytes,
            stage: "verified".into(),
        },
    );

    let ext = downloaded
        .saved_path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let version = downloaded.version.clone();
    let should_exit_for_windows_installer = cfg!(windows) && matches!(ext.as_str(), "exe" | "msi");

    let message = tokio::task::spawn_blocking(move || apply_verified_update(&downloaded))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;

    if should_exit_for_windows_installer {
        // Release the running executable, tray icon, and data-dir lock cleanly so the Windows
        // NSIS/MSI installer can replace `unisync-desktop.exe` without hitting a file-in-use block.
        let exit_app = app.clone();
        tauri::async_runtime::spawn(async move {
            let _install_guard = _install_guard;
            tokio::time::sleep(Duration::from_millis(450)).await;
            request_desktop_exit(&exit_app);
        });
        return Ok(format!(
            "Installer launched for v{version} — UniSync is closing to complete the update."
        ));
    }

    Ok(message)
}

#[tauri::command]
async fn set_update_prefs(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    auto_check_updates: bool,
    feed_url: String,
) -> Result<(), String> {
    let clean = feed_url.trim().to_string();
    let next_feed = if clean.is_empty() {
        default_feed_url()
    } else {
        clean
    };
    state
        .inner()
        .mutate_prefs_async(move |prefs| {
            prefs.auto_check_updates = auto_check_updates;
            prefs.sparkle_feed_url = next_feed;
        })
        .await?;
    let _ = app.emit("unisync://changed", ());
    Ok(())
}

// -----------------------------------------------------------------------------
// Tauri Commands — External Script Plugins & Authenticated MCP Server
// -----------------------------------------------------------------------------

#[tauri::command]
async fn list_plugins(state: State<'_, Arc<AppState>>) -> Result<Vec<PluginDto>, String> {
    let st = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        let discovered = st.plugin_host.discover().map_err(|e| e.to_string())?;
        Ok(discovered
            .into_iter()
            .map(|p| {
                let (approved, needs_reapproval) = match st.plugin_host.check_approval(&p.manifest) {
                    Ok(()) => (true, false),
                    Err(PluginError::VersionChangedRequiresReapproval { .. }) => (false, true),
                    Err(_) => (false, false),
                };
                PluginDto {
                    id: p.manifest.id,
                    name: p.manifest.name,
                    version: p.manifest.version,
                    description: p.manifest.description,
                    supported_types: p.manifest.supported_types,
                    approved,
                    needs_reapproval,
                }
            })
            .collect())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn approve_plugin(
    state: State<'_, Arc<AppState>>,
    plugin_id: String,
    version: String,
) -> Result<(), String> {
    let st = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        st.plugin_host
            .approve(&plugin_id, &version)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn revoke_plugin(state: State<'_, Arc<AppState>>, plugin_id: String) -> Result<(), String> {
    let st = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        st.plugin_host.revoke(&plugin_id).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

async fn build_plugin_input(
    engine: &Arc<UniSyncEngine>,
    mut record: PasteRecord,
) -> Result<PluginInput, String> {
    for representation in &mut record.representations {
        if representation.blob_ref.is_none()
            || !matches!(
                representation.rep_type,
                PasteType::Text
                    | PasteType::Url
                    | PasteType::Color
                    | PasteType::Html
                    | PasteType::Rtf
            )
        {
            continue;
        }
        let bytes = engine
            .load_representation_bytes(record.id, representation, Some(record.origin_device_id))
            .await
            .map_err(|_| "The full clipboard item is unavailable. Try again when it is online.")?;
        if representation.rep_type != PasteType::Rtf && std::str::from_utf8(&bytes).is_err() {
            return Err("The clipboard item's text is damaged.".into());
        }
        representation.inline_data = Some(bytes);
    }
    Ok(PluginInput::from_record(&record))
}

async fn apply_plugin_text_replacement(
    engine: &Arc<UniSyncEngine>,
    id: Uuid,
    original_revision: unisync_protocol::HlcTimestamp,
    plugin_id: &str,
    text: String,
    html: Option<String>,
) -> Result<String, String> {
    let current = load_paste_candidate(engine, id)?
        .ok_or("The clipboard item was removed while the plugin was running.")?;
    if current.updated_hlc != original_revision {
        return Err("The clipboard item changed while the plugin was running. Run it again on the latest version.".into());
    }

    match engine.edit_text(id, text.clone(), html.clone()).await {
        Ok(true) => Ok("Plugin updated clipboard item".into()),
        Ok(false) => Err("The plugin did not change the clipboard item.".into()),
        Err(unisync_core::EngineError::Storage(unisync_core::StorageError::MutationTooLarge { .. })) => {
            let probe = ClipboardProbe {
                source_app_name: Some(format!("Plugin: {plugin_id}")),
                ..Default::default()
            };
            let saved = engine
                .capture_manual_text(text, html, None, &probe)
                .await
                .map_err(|error| error.to_string())?;
            if saved.is_some() {
                Ok("Plugin saved the large result as a new clipboard item".into())
            } else {
                Err("The large plugin result could not be saved as a new clipboard item.".into())
            }
        }
        Err(error) => Err(error.to_string()),
    }
}

#[tauri::command]
async fn run_plugin_on_item(
    state: State<'_, Arc<AppState>>,
    plugin_id: String,
    item_id: String,
) -> Result<String, String> {
    let id = Uuid::parse_str(&item_id).map_err(|e| e.to_string())?;
    state.overlays.require_visible_content()?;
    let rec =
        load_paste_candidate(&state.engine, id)?.ok_or_else(|| "item not found".to_string())?;
    let original_revision = rec.updated_hlc;
    let input = build_plugin_input(&state.engine, rec).await?;
    let action = state
        .plugin_host
        .run_plugin(&plugin_id, &input)
        .await
        .map_err(|e| e.to_string())?;

    match action {
        PluginAction::ReplaceClipboard { text, html } => {
            let _edit_guard = state.text_edit_lock.lock().await;
            state.overlays.require_visible_content()?;
            apply_plugin_text_replacement(&state.engine, id, original_revision, &plugin_id, text, html)
                .await
        }
        PluginAction::NewPaste { text, html, tags } => {
            let probe = ClipboardProbe {
                source_app_name: Some(format!("Plugin: {plugin_id}")),
                ..Default::default()
            };
            if let Some(saved) = state
                .engine
                .capture_manual_text(text, html, None, &probe)
                .await
                .map_err(|e| e.to_string())?
            {
                if !tags.is_empty() {
                    let _ = state.engine.set_tags(saved.id, tags).await;
                }
            }
            Ok("Plugin created new clipboard item".into())
        }
        PluginAction::Notification { title, body } => Ok(format!("{title}: {body}")),
        PluginAction::OpenUrl { url } => {
            let validated = native_security::validate_http_url(&url)?;
            let display = validated.to_string();
            tokio::task::spawn_blocking(move || open_url_in_os(&validated))
                .await
                .map_err(|e| e.to_string())??;
            Ok(format!("Opened {display}"))
        }
        PluginAction::NoOp => Ok("Plugin completed".into()),
    }
}

async fn start_mcp_server_with_fallback(
    engine: Arc<UniSyncEngine>,
    data_dir: &Path,
) -> Result<RunningMcpHttp, String> {
    let handler = Arc::new(McpHandler::with_engine(engine));
    let data_dir_owned = data_dir.to_path_buf();
    let (_, token) = tokio::task::spawn_blocking(move || load_or_create_mcp_token(&data_dir_owned))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    let preferred = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 14130);
    match spawn_http_mcp_server(preferred, token.clone(), handler.clone()).await {
        Ok(srv) => Ok(srv),
        Err(_) => {
            let fallback = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
            spawn_http_mcp_server(fallback, token, handler)
                .await
                .map_err(|e| e.to_string())
        }
    }
}

#[tauri::command]
async fn set_mcp_enabled(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    enabled: bool,
) -> Result<StatusDto, String> {
    if !enabled {
        state
            .inner()
            .mutate_prefs_async(|prefs| {
                prefs.mcp_enabled = false;
            })
            .await?;
        let srv = lock_unpoisoned(&state.mcp_server).take();
        if let Some(srv) = srv {
            state.mcp_running.store(false, Ordering::Release);
            srv.shutdown();
        }
        let _ = app.emit("unisync://changed", ());
        return Ok(state.build_status_dto(true).await);
    }

    let mut started_here = false;
    let already_running = lock_unpoisoned(&state.mcp_server).is_some();
    if !already_running {
        let srv = start_mcp_server_with_fallback(state.engine.clone(), &state.data_dir).await?;
        let mut guard = lock_unpoisoned(&state.mcp_server);
        if state.shutting_down.load(Ordering::Acquire) || guard.is_some() {
            drop(guard);
            srv.shutdown();
        } else {
            *guard = Some(srv);
            state.mcp_running.store(true, Ordering::Release);
            started_here = true;
        }
    }

    if let Err(err) = state
        .inner()
        .mutate_prefs_async(|prefs| {
            prefs.mcp_enabled = true;
        })
        .await
    {
        if started_here {
            let srv = lock_unpoisoned(&state.mcp_server).take();
            if let Some(srv) = srv {
                state.mcp_running.store(false, Ordering::Release);
                srv.shutdown();
            }
        }
        return Err(err);
    }
    let _ = app.emit("unisync://changed", ());
    Ok(state.build_status_dto(true).await)
}

// -----------------------------------------------------------------------------
// Tauri Commands — Setup & Settings
// -----------------------------------------------------------------------------

#[tauri::command]
async fn complete_setup(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    device_name: String,
    enable_capture: bool,
    autostart: bool,
) -> Result<(), String> {
    let clean_name = device_name.trim().to_string();
    let updated_name = if !clean_name.is_empty() {
        Some(
            state
                .engine
                .update_device_name_async(clean_name)
                .await
                .map_err(|e| e.to_string())?,
        )
    } else {
        None
    };

    let st = state.inner().clone();
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        if st.shutting_down.load(Ordering::Acquire) {
            return Err("Desktop host is shutting down.".into());
        }
        let _writer = lock_unpoisoned(&st.prefs_writer);
        if st.shutting_down.load(Ordering::Acquire) {
            return Err("Desktop host is shutting down.".into());
        }
        let prev_prefs = read_unpoisoned(&st.prefs).clone();
        let prev_autostart = prev_prefs.autostart;
        let prev_effective_autostart = lock_unpoisoned(&st.effective_os).launch_at_login;
        let apply_os = autostart || prev_autostart != autostart;

        if apply_os {
            apply_os_autostart(autostart)?;
        }

        let mut candidate = prev_prefs;
        candidate.setup_completed = true;
        candidate.capture_enabled = enable_capture;
        if let Some(name) = updated_name {
            candidate.device_name = Some(name);
        }
        candidate.autostart = autostart;
        let policy = privacy_policy_from_prefs(&candidate);

        if let Err(err) = write_desktop_prefs_to_dir(&st.data_dir, &candidate) {
            if apply_os {
                let rollback_target = prev_effective_autostart.unwrap_or(prev_autostart);
                if rollback_target != autostart {
                    if apply_os_autostart(rollback_target).is_ok() {
                        lock_unpoisoned(&st.effective_os).launch_at_login = Some(rollback_target);
                    } else {
                        lock_unpoisoned(&st.effective_os).launch_at_login = None;
                    }
                } else {
                    lock_unpoisoned(&st.effective_os).launch_at_login = Some(autostart);
                }
            }
            return Err(err);
        }

        *write_unpoisoned(&st.prefs) = candidate;
        if apply_os {
            lock_unpoisoned(&st.effective_os).launch_at_login = Some(autostart);
        }
        // Apply runtime privacy policy inside `prefs_writer` so setup completion cannot race
        // concurrent capture or excluded-app updates.
        st.apply_privacy_to_services(policy);
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())??;

    refresh_tray(&app, state.inner()).await;
    let _ = app.emit("unisync://changed", ());
    Ok(())
}

#[tauri::command]
async fn set_device_name(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    device_name: String,
) -> Result<(), String> {
    let clean = state
        .engine
        .update_device_name_async(device_name)
        .await
        .map_err(|e| e.to_string())?;
    state
        .inner()
        .mutate_prefs_async(move |prefs| {
            prefs.device_name = Some(clean);
        })
        .await?;
    refresh_tray(&app, state.inner()).await;
    let _ = app.emit("unisync://changed", ());
    Ok(())
}

#[tauri::command]
async fn set_capture_enabled(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    enabled: bool,
) -> Result<(), String> {
    apply_capture_enabled(&app, state.inner(), enabled).await
}

#[tauri::command]
async fn set_automatic_clipboard_sync(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    enabled: bool,
) -> Result<(), String> {
    apply_automatic_clipboard_sync(&app, state.inner(), enabled).await
}

#[tauri::command]
async fn set_hotkey(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    hotkey: String,
) -> Result<(), String> {
    let clean = hotkey.trim().to_string();
    if clean.is_empty() {
        return Err("hotkey cannot be empty".into());
    }
    let st = state.inner().clone();
    let app_for_reg = app.clone();
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        if st.shutting_down.load(Ordering::Acquire) {
            return Err("Desktop host is shutting down.".into());
        }
        let _writer = lock_unpoisoned(&st.prefs_writer);
        if st.shutting_down.load(Ordering::Acquire) {
            return Err("Desktop host is shutting down.".into());
        }
        let prev_prefs = read_unpoisoned(&st.prefs).clone();
        let prev_hotkeys = prev_prefs.effective_hotkeys();
        let mut updated_hotkeys = prev_hotkeys.clone();
        updated_hotkeys.quick_shelf = clean.clone();
        hotkeys::validate_hotkey_prefs(&updated_hotkeys)?;

        let reg_result = hotkeys::register_hotkey_prefs_with_shutdown(
            &app_for_reg,
            &updated_hotkeys,
            &st.shutting_down,
            handle_hotkey_action,
        );
        if st.shutting_down.load(Ordering::Acquire) {
            lock_unpoisoned(&st.effective_os).hotkey_preset = None;
            return Err("Desktop host is shutting down.".into());
        }
        let report = match reg_result {
            Ok(report) => report,
            Err(err) => {
                let rb_result = hotkeys::register_hotkey_prefs_with_shutdown(
                    &app_for_reg,
                    &prev_hotkeys,
                    &st.shutting_down,
                    handle_hotkey_action,
                );
                let (rb_any, rb_preset) =
                    remote_host::evaluate_hotkey_registration(&prev_hotkeys, &rb_result);
                st.hotkey_registered.store(rb_any, Ordering::Relaxed);
                lock_unpoisoned(&st.effective_os).hotkey_preset = rb_preset;
                return Err(err);
            }
        };
        let expected = updated_hotkeys.bindings().len();
        if !report.failed.is_empty() || report.registered.len() != expected {
            let rb_result = hotkeys::register_hotkey_prefs_with_shutdown(
                &app_for_reg,
                &prev_hotkeys,
                &st.shutting_down,
                handle_hotkey_action,
            );
            let (rb_any, rb_preset) =
                remote_host::evaluate_hotkey_registration(&prev_hotkeys, &rb_result);
            st.hotkey_registered.store(rb_any, Ordering::Relaxed);
            lock_unpoisoned(&st.effective_os).hotkey_preset = rb_preset;
            let msg = if report.failed.is_empty() {
                format!(
                    "Only {} of {} shortcuts registered with the OS.",
                    report.registered.len(),
                    expected
                )
            } else {
                report
                    .failed
                    .into_iter()
                    .map(|(_, e)| e)
                    .collect::<Vec<_>>()
                    .join("; ")
            };
            return Err(msg);
        }

        let (any_registered, effective_preset) =
            remote_host::evaluate_hotkey_registration(&updated_hotkeys, &Ok(report));

        let mut candidate = prev_prefs;
        candidate.hotkey = clean;
        candidate.hotkeys = Some(updated_hotkeys);

        if let Err(err) = write_desktop_prefs_to_dir(&st.data_dir, &candidate) {
            if st.shutting_down.load(Ordering::Acquire) {
                lock_unpoisoned(&st.effective_os).hotkey_preset = None;
                return Err("Desktop host is shutting down.".into());
            }
            let rb_result = hotkeys::register_hotkey_prefs_with_shutdown(
                &app_for_reg,
                &prev_hotkeys,
                &st.shutting_down,
                handle_hotkey_action,
            );
            let (rb_any, rb_preset) =
                remote_host::evaluate_hotkey_registration(&prev_hotkeys, &rb_result);
            st.hotkey_registered.store(rb_any, Ordering::Relaxed);
            lock_unpoisoned(&st.effective_os).hotkey_preset = rb_preset;
            return Err(err);
        }

        *write_unpoisoned(&st.prefs) = candidate;
        st.hotkey_registered
            .store(any_registered, Ordering::Relaxed);
        lock_unpoisoned(&st.effective_os).hotkey_preset = effective_preset;
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())??;

    let _ = app.emit("unisync://changed", ());
    Ok(())
}

#[tauri::command]
async fn set_local_only_delete(
    state: State<'_, Arc<AppState>>,
    local_only: bool,
) -> Result<(), String> {
    state
        .inner()
        .mutate_prefs_async(move |prefs| {
            prefs.local_only_delete = local_only;
        })
        .await
}

#[tauri::command]
async fn set_url_previews_enabled(
    state: State<'_, Arc<AppState>>,
    enabled: bool,
) -> Result<(), String> {
    state
        .inner()
        .mutate_prefs_async(move |prefs| {
            prefs.url_previews_enabled = enabled;
        })
        .await?;
    state.engine.set_url_previews_enabled(enabled);
    Ok(())
}

#[tauri::command]
async fn set_incoming_sync_toasts(
    state: State<'_, Arc<AppState>>,
    enabled: bool,
) -> Result<(), String> {
    state
        .inner()
        .mutate_prefs_async(move |prefs| {
            prefs.incoming_sync_toasts = enabled;
        })
        .await
}

#[tauri::command]
async fn set_retention_policy(
    state: State<'_, Arc<AppState>>,
    media_ttl_days: u32,
    max_storage_mb: u32,
) -> Result<(), String> {
    let days = media_ttl_days.clamp(1, 365);
    let mb = max_storage_mb.clamp(128, 102_400);
    state
        .inner()
        .mutate_prefs_async(move |prefs| {
            prefs.media_ttl_days = days;
            prefs.max_storage_mb = mb;
        })
        .await?;
    state.engine.set_retention_policy(
        (days as u64) * 24 * 60 * 60 * 1000,
        (mb as u64) * 1024 * 1024,
    );
    Ok(())
}

#[tauri::command]
async fn set_excluded_apps(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    apps: Vec<String>,
) -> Result<(), String> {
    let st = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        mutate_privacy_prefs_transactional(
            &st.prefs,
            &st.prefs_writer,
            &st.data_dir,
            |prefs| {
                prefs.excluded_apps = apps;
            },
            |policy| {
                st.apply_privacy_to_services(policy.clone());
            },
        )
    })
    .await
    .map_err(|e| e.to_string())??;
    let _ = app.emit("unisync://changed", ());
    Ok(())
}

#[tauri::command]
async fn set_wayland_capture_unknown_source(
    app: AppHandle,
    window: tauri::WebviewWindow,
    state: State<'_, Arc<AppState>>,
    enabled: bool,
) -> Result<(), String> {
    if window.label() != overlay_windows::MAIN_WINDOW_LABEL {
        return Err("This setting is available only in the main UniSync window.".into());
    }
    if !cfg!(target_os = "linux") {
        return Err("This setting is available only on Linux.".into());
    }
    let st = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        mutate_privacy_prefs_transactional(
            &st.prefs,
            &st.prefs_writer,
            &st.data_dir,
            |prefs| prefs.wayland_capture_unknown_source = enabled,
            |_| {
                #[cfg(target_os = "linux")]
                unisync_platform_linux::set_wayland_capture_unknown_source(enabled);
            },
        )
    })
    .await
    .map_err(|err| err.to_string())??;
    let _ = app.emit("unisync://changed", ());
    Ok(())
}

#[allow(dead_code)]
const MAX_AUTOSTART_ENTRY_BYTES: u64 = 64 * 1024;

#[allow(dead_code)]
fn normalize_windows_exe_path(raw: &str) -> String {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix(r"\\?\")
        .or_else(|| trimmed.strip_prefix("//?/"))
        .unwrap_or(trimmed);
    stripped
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

#[allow(dead_code)]
fn extract_windows_command_exe(command: &str) -> Option<&str> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix('"') {
        let (exe, _tail) = rest.split_once('"')?;
        let exe = exe.trim();
        (!exe.is_empty()).then_some(exe)
    } else {
        trimmed.split_whitespace().next().filter(|s| !s.is_empty())
    }
}

/// Validates a Windows `HKCU\...\Run\UniSync` command string against `expected_exe`.
#[allow(dead_code)]
fn validate_windows_autostart_command(command: &str, expected_exe: &Path) -> bool {
    let expected = normalize_windows_exe_path(&expected_exe.to_string_lossy());
    if expected.is_empty() {
        return false;
    }
    let Some(cmd_exe) = extract_windows_command_exe(command) else {
        return false;
    };
    normalize_windows_exe_path(cmd_exe) == expected
}

/// Evaluates a Windows autostart registry probe result into `Some(true)` / `Some(false)` / `None`.
#[cfg(test)]
fn evaluate_windows_autostart_probe(
    probe: std::io::Result<Option<String>>,
    expected_exe: &Path,
) -> Option<bool> {
    match probe {
        Ok(Some(cmd)) => Some(validate_windows_autostart_command(&cmd, expected_exe)),
        Ok(None) => Some(false),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Some(false),
        Err(_) => None,
    }
}

#[allow(dead_code)]
fn normalize_unix_path_str(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed == "/" {
        "/".to_string()
    } else {
        trimmed.trim_end_matches('/').to_string()
    }
}

#[allow(dead_code)]
fn enclosing_macos_app_bundle_path(exe_path: &Path) -> Option<String> {
    let normalized = normalize_unix_path_str(&exe_path.to_string_lossy().replace('\\', "/"));
    if normalized.is_empty() {
        return None;
    }
    for ancestor in Path::new(&normalized).ancestors() {
        let is_app = ancestor
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("app"));
        let has_stem = ancestor.file_stem().is_some_and(|stem| !stem.is_empty());
        if is_app && has_stem {
            let bundle = normalize_unix_path_str(&ancestor.to_string_lossy().replace('\\', "/"));
            if !bundle.is_empty() {
                return Some(bundle);
            }
        }
    }
    None
}

#[allow(dead_code)]
fn strip_xml_comments(input: &str) -> Option<String> {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        let after_open = &rest[start + "<!--".len()..];
        let end = after_open.find("-->")?;
        rest = &after_open[end + "-->".len()..];
    }
    out.push_str(rest);
    Some(out)
}

#[allow(dead_code)]
fn decode_xml_numeric_entity(entity: &str) -> Option<char> {
    let digits = entity.strip_prefix('#')?;
    let code = if let Some(hex) = digits
        .strip_prefix('x')
        .or_else(|| digits.strip_prefix('X'))
    {
        if hex.is_empty() {
            return None;
        }
        u32::from_str_radix(hex, 16).ok()?
    } else {
        if digits.is_empty() {
            return None;
        }
        digits.parse::<u32>().ok()?
    };
    if code == 0 {
        return None;
    }
    char::from_u32(code)
}

#[allow(dead_code)]
fn xml_unescape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(amp_idx) = rest.find('&') {
        out.push_str(&rest[..amp_idx]);
        let after_amp = &rest[amp_idx + 1..];
        if let Some(semi_idx) = after_amp.find(';') {
            let entity = &after_amp[..semi_idx];
            let decoded = match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ => decode_xml_numeric_entity(entity),
            };
            if let Some(ch) = decoded {
                out.push(ch);
                rest = &after_amp[semi_idx + 1..];
                continue;
            }
        }
        out.push('&');
        rest = after_amp;
    }
    out.push_str(rest);
    out
}

#[allow(dead_code)]
const MAX_PLIST_DEPTH: usize = 32;

#[allow(dead_code)]
#[derive(Debug, PartialEq, Eq)]
enum PlistValue {
    String(String),
    Bool(bool),
    Array(Vec<PlistValue>),
    Dict(Vec<(String, PlistValue)>),
    Other,
}

#[allow(dead_code)]
struct PlistParser<'a> {
    rest: &'a str,
}

#[allow(dead_code)]
impl<'a> PlistParser<'a> {
    fn skip_ws(&mut self) {
        self.rest = self.rest.trim_start();
    }

    fn skip_prolog(&mut self) -> Option<()> {
        self.rest = self.rest.strip_prefix('\u{feff}').unwrap_or(self.rest);
        loop {
            self.skip_ws();
            if let Some(after_pi) = self.rest.strip_prefix("<?") {
                let end = after_pi.find("?>")?;
                self.rest = &after_pi[end + "?>".len()..];
            } else if let Some(after_dt) = self.rest.strip_prefix("<!DOCTYPE") {
                if !after_dt.starts_with(|c: char| c.is_ascii_whitespace()) {
                    return None;
                }
                self.skip_doctype()?;
            } else {
                break;
            }
        }
        Some(())
    }

    fn skip_doctype(&mut self) -> Option<()> {
        let mut quote: Option<char> = None;
        let mut bracket_depth: usize = 0;
        for (idx, ch) in self.rest.char_indices() {
            if let Some(q) = quote {
                if ch == q {
                    quote = None;
                }
                continue;
            }
            match ch {
                '"' | '\'' => quote = Some(ch),
                '[' => bracket_depth += 1,
                ']' => bracket_depth = bracket_depth.saturating_sub(1),
                '>' if bracket_depth == 0 => {
                    self.rest = &self.rest[idx + 1..];
                    return Some(());
                }
                _ => {}
            }
        }
        None
    }

    fn read_open_tag(&mut self) -> Option<(&'a str, bool)> {
        self.skip_ws();
        let rest = self.rest.strip_prefix('<')?;
        if rest.starts_with('/') || rest.starts_with('?') || rest.starts_with('!') {
            return None;
        }
        let mut quote: Option<char> = None;
        let mut end_idx: Option<usize> = None;
        for (idx, ch) in rest.char_indices() {
            if let Some(q) = quote {
                if ch == q {
                    quote = None;
                }
                continue;
            }
            match ch {
                '"' | '\'' => quote = Some(ch),
                '<' => return None,
                '>' => {
                    end_idx = Some(idx);
                    break;
                }
                _ => {}
            }
        }
        let end_idx = end_idx?;
        let inside = &rest[..end_idx];
        let (body, self_closing) = match inside.trim_end().strip_suffix('/') {
            Some(stripped) => (stripped, true),
            None => (inside, false),
        };
        let name_end = body
            .find(|c: char| c.is_ascii_whitespace())
            .unwrap_or(body.len());
        let name = &body[..name_end];
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':' | b'.'))
        {
            return None;
        }
        self.rest = &rest[end_idx + 1..];
        Some((name, self_closing))
    }

    fn expect_close_tag(&mut self, expected: &str) -> Option<()> {
        self.skip_ws();
        let rest = self.rest.strip_prefix("</")?;
        let end_idx = rest.find('>')?;
        if rest[..end_idx].trim() != expected {
            return None;
        }
        self.rest = &rest[end_idx + 1..];
        Some(())
    }

    fn read_text_until_close_tag(&mut self, tag: &str) -> Option<String> {
        let lt_idx = self.rest.find('<')?;
        let text = &self.rest[..lt_idx];
        self.rest = &self.rest[lt_idx..];
        self.expect_close_tag(tag)?;
        Some(xml_unescape(text))
    }

    fn parse_value(&mut self, depth: usize) -> Option<PlistValue> {
        if depth > MAX_PLIST_DEPTH {
            return None;
        }
        let (tag, self_closing) = self.read_open_tag()?;
        match tag {
            "true" => {
                if !self_closing {
                    self.expect_close_tag("true")?;
                }
                Some(PlistValue::Bool(true))
            }
            "false" => {
                if !self_closing {
                    self.expect_close_tag("false")?;
                }
                Some(PlistValue::Bool(false))
            }
            "string" => {
                if self_closing {
                    Some(PlistValue::String(String::new()))
                } else {
                    Some(PlistValue::String(self.read_text_until_close_tag("string")?))
                }
            }
            "integer" | "real" | "date" | "data" => {
                if !self_closing {
                    let _ = self.read_text_until_close_tag(tag)?;
                }
                Some(PlistValue::Other)
            }
            "array" => {
                if self_closing {
                    return Some(PlistValue::Array(Vec::new()));
                }
                let mut items = Vec::new();
                loop {
                    self.skip_ws();
                    if self.rest.starts_with("</") {
                        self.expect_close_tag("array")?;
                        return Some(PlistValue::Array(items));
                    }
                    items.push(self.parse_value(depth + 1)?);
                }
            }
            "dict" => {
                if self_closing {
                    return Some(PlistValue::Dict(Vec::new()));
                }
                let mut entries = Vec::new();
                loop {
                    self.skip_ws();
                    if self.rest.starts_with("</") {
                        self.expect_close_tag("dict")?;
                        return Some(PlistValue::Dict(entries));
                    }
                    let (key_tag, key_self_closing) = self.read_open_tag()?;
                    if key_tag != "key" {
                        return None;
                    }
                    let key = if key_self_closing {
                        String::new()
                    } else {
                        self.read_text_until_close_tag("key")?
                    };
                    let value = self.parse_value(depth + 1)?;
                    entries.push((key, value));
                }
            }
            _ => None,
        }
    }
}

#[allow(dead_code)]
fn parse_plist_root_dict(content: &str) -> Option<Vec<(String, PlistValue)>> {
    let stripped = strip_xml_comments(content)?;
    let mut parser = PlistParser { rest: &stripped };
    parser.skip_prolog()?;
    let (root_tag, root_self_closing) = parser.read_open_tag()?;
    if root_tag != "plist" || root_self_closing {
        return None;
    }
    let root_val = parser.parse_value(0)?;
    parser.expect_close_tag("plist")?;
    parser.skip_ws();
    if !parser.rest.is_empty() {
        return None;
    }
    match root_val {
        PlistValue::Dict(entries) => Some(entries),
        _ => None,
    }
}

#[allow(dead_code)]
fn plist_dict_get<'a>(entries: &'a [(String, PlistValue)], key: &str) -> Option<&'a PlistValue> {
    entries
        .iter()
        .rev()
        .find_map(|(k, v)| (k == key).then_some(v))
}

#[allow(dead_code)]
fn plist_string_array(value: &PlistValue) -> Option<Vec<&str>> {
    let PlistValue::Array(items) = value else {
        return None;
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let PlistValue::String(s) = item else {
            return None;
        };
        out.push(s.as_str());
    }
    Some(out)
}

#[allow(dead_code)]
fn macos_open_targets_bundle(args: &[&str], bundle_path: &str) -> bool {
    let open_opts = match args.iter().position(|&arg| arg == "--args") {
        Some(idx) => &args[..idx],
        None => args,
    };
    open_opts
        .windows(2)
        .any(|pair| pair[0] == "-a" && normalize_unix_path_str(pair[1]) == bundle_path)
}

/// Validates a macOS `com.unisync.desktop.plist` LaunchAgent file's contents against `expected_exe`.
#[allow(dead_code)]
fn validate_macos_launch_agent_plist(content: &str, expected_exe: &Path) -> bool {
    let expected_norm = normalize_unix_path_str(&expected_exe.to_string_lossy().replace('\\', "/"));
    if expected_norm.is_empty() {
        return false;
    }

    let Some(dict) = parse_plist_root_dict(content) else {
        return false;
    };

    if matches!(
        plist_dict_get(&dict, "Disabled"),
        Some(PlistValue::Bool(true))
    ) {
        return false;
    }
    if !matches!(
        plist_dict_get(&dict, "Label"),
        Some(PlistValue::String(label)) if label == "com.unisync.desktop"
    ) {
        return false;
    }
    if !matches!(
        plist_dict_get(&dict, "RunAtLoad"),
        Some(PlistValue::Bool(true))
    ) {
        return false;
    }

    let program = match plist_dict_get(&dict, "Program") {
        Some(PlistValue::String(prog)) => Some(prog.as_str()),
        Some(_) => return false,
        None => None,
    };
    let program_args = match plist_dict_get(&dict, "ProgramArguments") {
        Some(val) => match plist_string_array(val) {
            Some(args) => Some(args),
            None => return false,
        },
        None => None,
    };

    let (exe, open_tail_args): (&str, &[&str]) = if let Some(prog) = program {
        let tail = program_args
            .as_deref()
            .and_then(|args| args.get(1..))
            .unwrap_or(&[]);
        (prog, tail)
    } else if let Some(args) = program_args.as_deref() {
        let Some((first, tail)) = args.split_first() else {
            return false;
        };
        (*first, tail)
    } else {
        return false;
    };

    if normalize_unix_path_str(exe) == expected_norm {
        return true;
    }

    if (exe == "/usr/bin/open" || exe == "open")
        && enclosing_macos_app_bundle_path(expected_exe)
            .is_some_and(|bundle_path| macos_open_targets_bundle(open_tail_args, &bundle_path))
    {
        return true;
    }

    false
}

#[allow(dead_code)]
fn unescape_xdg_desktop_string(raw: &str) -> Option<String> {
    let mut decoded = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        decoded.push(if ch == '\\' {
            match chars.next()? {
                '\\' => '\\',
                's' => ' ',
                'n' => '\n',
                't' => '\t',
                'r' => '\r',
                _ => return None,
            }
        } else {
            ch
        });
    }
    Some(decoded)
}

#[allow(dead_code)]
fn extract_xdg_exec_program(raw: &str) -> Option<String> {
    let trimmed = raw.trim_start();
    if trimmed.is_empty() {
        return None;
    }
    let mut chars = trimmed.chars().peekable();
    let mut out = String::new();
    if chars.peek() == Some(&'"') {
        chars.next();
        let mut closed = false;
        while let Some(ch) = chars.next() {
            match ch {
                '\\' => {
                    let escaped = chars.next()?;
                    if !matches!(escaped, '\\' | '"' | '$' | '\x60') {
                        return None;
                    }
                    out.push(escaped);
                }
                '"' => {
                    closed = true;
                    break;
                }
                '%' => {
                    if chars.peek() == Some(&'%') {
                        chars.next();
                    }
                    out.push('%');
                }
                other => out.push(other),
            }
        }
        if !closed || chars.peek().is_some_and(|ch| !ch.is_ascii_whitespace()) {
            return None;
        }
    } else {
        while let Some(ch) = chars.next() {
            if ch.is_ascii_whitespace() {
                break;
            }
            if ch == '%' {
                if chars.peek() == Some(&'%') {
                    chars.next();
                }
                out.push('%');
            } else {
                out.push(ch);
            }
        }
    }
    (!out.is_empty()).then_some(out)
}

/// Validates a Linux XDG `.desktop` autostart entry's contents against `expected_exe`.
#[allow(dead_code)]
fn validate_linux_desktop_entry(content: &str, expected_exe: &Path) -> bool {
    let expected_norm = normalize_unix_path_str(&expected_exe.to_string_lossy());
    if expected_norm.is_empty() {
        return false;
    }

    let mut saw_desktop_entry = false;
    let mut in_desktop_entry = false;
    let mut entry_type: Option<&str> = None;
    let mut exec_val: Option<&str> = None;
    let mut hidden = false;
    let mut gnome_enabled = true;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_desktop_entry = line == "[Desktop Entry]";
            if in_desktop_entry {
                saw_desktop_entry = true;
            }
            continue;
        }
        if !in_desktop_entry {
            continue;
        }
        let Some((key, val)) = line.split_once('=') else {
            continue;
        };
        match key.trim() {
            "Type" => entry_type = Some(val.trim()),
            "Exec" => exec_val = Some(val.trim()),
            "Hidden" => hidden = val.trim().eq_ignore_ascii_case("true"),
            "X-GNOME-Autostart-enabled" => {
                gnome_enabled = !val.trim().eq_ignore_ascii_case("false");
            }
            _ => {}
        }
    }

    if !saw_desktop_entry || hidden || !gnome_enabled || entry_type != Some("Application") {
        return false;
    }
    let Some(exec_str) = exec_val else {
        return false;
    };
    unescape_xdg_desktop_string(exec_str)
        .and_then(|decoded| extract_xdg_exec_program(&decoded))
        // Older UniSync versions wrote only the Exec quote escapes.
        .or_else(|| extract_xdg_exec_program(exec_str))
        .is_some_and(|program| normalize_unix_path_str(&program) == expected_norm)
}

#[cfg(target_os = "linux")]
fn linux_autostart_executable(
    appimage: Option<std::ffi::OsString>,
    current_exe: impl FnOnce() -> std::io::Result<PathBuf>,
) -> std::io::Result<PathBuf> {
    match appimage
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
    {
        Some(path) => Ok(path),
        None => current_exe(),
    }
}

#[allow(dead_code)]
fn evaluate_autostart_read_result(
    read_res: std::io::Result<String>,
    expected_exe: &Path,
    validator: fn(&str, &Path) -> bool,
) -> Option<bool> {
    match read_res {
        Ok(content) => Some(validator(&content, expected_exe)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Some(false),
        Err(_) => None,
    }
}

#[allow(dead_code)]
fn detect_file_autostart_enabled(
    path: &Path,
    expected_exe: &Path,
    validator: fn(&str, &Path) -> bool,
) -> Option<bool> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::OpenOptionsExt;
        // Never wait on a FIFO or follow a substituted symlink during an RPC.
        options.custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Some(false),
        Err(_) => return None,
    };
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_AUTOSTART_ENTRY_BYTES {
        return Some(false);
    }
    let mut content = String::new();
    file.take(MAX_AUTOSTART_ENTRY_BYTES + 1)
        .read_to_string(&mut content)
        .ok()?;
    if content.len() as u64 > MAX_AUTOSTART_ENTRY_BYTES {
        return None;
    }
    evaluate_autostart_read_result(Ok(content), expected_exe, validator)
}

/// Probes the OS launch-at-login registration without mutating system state.
///
/// Validates the actual autostart entry content against the current UniSync executable so empty,
/// malformed, disabled, or obsolete registrations never report `Some(true)`. Returns `Some(false)`
/// when absent or invalid, and `None` when the OS registration cannot be reliably read.
fn detect_os_autostart_enabled() -> Option<bool> {
    #[cfg(windows)]
    {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
        use windows::Win32::System::Registry::{
            RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
            REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE,
        };

        let exe = std::env::current_exe().ok()?;
        let to_wide =
            |s: &str| -> Vec<u16> { OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect() };
        let subkey = to_wide(r"Software\Microsoft\Windows\CurrentVersion\Run");
        let value_name = to_wide("UniSync");
        let mut hkey = HKEY::default();
        let open_status = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                Some(0),
                KEY_READ,
                &mut hkey,
            )
        };
        if open_status == ERROR_FILE_NOT_FOUND {
            return Some(false);
        }
        if open_status.is_err() {
            return None;
        }

        let mut reg_type = REG_VALUE_TYPE::default();
        let mut byte_len: u32 = 0;
        let size_status = unsafe {
            RegQueryValueExW(
                hkey,
                PCWSTR(value_name.as_ptr()),
                None,
                Some(&mut reg_type),
                None,
                Some(&mut byte_len),
            )
        };
        if size_status == ERROR_FILE_NOT_FOUND {
            let _ = unsafe { RegCloseKey(hkey) };
            return Some(false);
        }
        if size_status.is_err() {
            let _ = unsafe { RegCloseKey(hkey) };
            return None;
        }
        if (reg_type != REG_SZ && reg_type != REG_EXPAND_SZ)
            || byte_len == 0
            || u64::from(byte_len) > MAX_AUTOSTART_ENTRY_BYTES
        {
            let _ = unsafe { RegCloseKey(hkey) };
            return Some(false);
        }

        let mut buf = vec![0u8; byte_len as usize];
        let mut read_len = byte_len;
        let read_status = unsafe {
            RegQueryValueExW(
                hkey,
                PCWSTR(value_name.as_ptr()),
                None,
                Some(&mut reg_type),
                Some(buf.as_mut_ptr()),
                Some(&mut read_len),
            )
        };
        let _ = unsafe { RegCloseKey(hkey) };
        if read_status == ERROR_FILE_NOT_FOUND {
            return Some(false);
        }
        if read_status.is_err() {
            return None;
        }
        if reg_type != REG_SZ && reg_type != REG_EXPAND_SZ {
            return Some(false);
        }
        let used = (read_len as usize).min(buf.len());
        let units: Vec<u16> = buf[..used]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&chunk| u16::from_le_bytes(chunk))
            .collect();
        let nul_pos = units.iter().position(|&u| u == 0).unwrap_or(units.len());
        let Ok(command) = String::from_utf16(&units[..nul_pos]) else {
            return Some(false);
        };
        if !validate_windows_autostart_command(&command, &exe) {
            return Some(false);
        }
        let approved =
            to_wide(r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run");
        let mut hkey = HKEY::default();
        let open = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(approved.as_ptr()),
                None,
                KEY_READ,
                &mut hkey,
            )
        };
        if open == ERROR_FILE_NOT_FOUND {
            return Some(true);
        }
        if open.is_err() {
            return None;
        }
        let mut data = [0u8; 16];
        let mut size = data.len() as u32;
        let mut kind = REG_VALUE_TYPE(0);
        let status = unsafe {
            RegQueryValueExW(
                hkey,
                PCWSTR(value_name.as_ptr()),
                None,
                Some(&mut kind),
                Some(data.as_mut_ptr()),
                Some(&mut size),
            )
        };
        let _ = unsafe { RegCloseKey(hkey) };
        if status == ERROR_FILE_NOT_FOUND {
            Some(true)
        } else if status.is_ok()
            && kind == windows::Win32::System::Registry::REG_BINARY
            && size >= 4
        {
            match u32::from_le_bytes(data[..4].try_into().ok()?) {
                2 | 6 => Some(true),
                3 | 7 => Some(false),
                _ => None,
            }
        } else {
            None
        }
    }
    #[cfg(target_os = "macos")]
    {
        let exe = std::env::current_exe().ok()?;
        let path = unisync_platform_macos::launch_agent_plist_path().ok()?;
        detect_file_autostart_enabled(&path, &exe, validate_macos_launch_agent_plist)
    }
    #[cfg(target_os = "linux")]
    {
        let exe = linux_autostart_executable(std::env::var_os("APPIMAGE"), std::env::current_exe)
            .ok()?;
        let dir = unisync_platform_linux::resolve_xdg_autostart_dir(
            std::env::var_os("XDG_CONFIG_HOME").as_deref(),
            std::env::var_os("HOME").as_deref(),
        )
        .ok()?;
        detect_file_autostart_enabled(
            &dir.join("unisync.desktop"),
            &exe,
            validate_linux_desktop_entry,
        )
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        None
    }
}

pub(crate) fn apply_os_autostart(enabled: bool) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    #[cfg(windows)]
    {
        platform_set_autostart(enabled, &exe).map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "macos")]
    {
        mac_set_autostart(enabled, &exe).map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "linux")]
    {
        linux_set_autostart(enabled, &exe.to_string_lossy()).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
async fn set_autostart(state: State<'_, Arc<AppState>>, enabled: bool) -> Result<(), String> {
    let st = state.inner().clone();
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        if st.shutting_down.load(Ordering::Acquire) {
            return Err("Desktop host is shutting down.".into());
        }
        let _writer = lock_unpoisoned(&st.prefs_writer);
        if st.shutting_down.load(Ordering::Acquire) {
            return Err("Desktop host is shutting down.".into());
        }
        let prev_prefs = read_unpoisoned(&st.prefs).clone();
        let prev_autostart = prev_prefs.autostart;
        let prev_effective = detect_os_autostart_enabled();

        apply_os_autostart(enabled)?;

        let mut candidate = prev_prefs;
        candidate.autostart = enabled;
        let save = if detect_os_autostart_enabled() == Some(enabled) {
            write_desktop_prefs_to_dir(&st.data_dir, &candidate)
        } else {
            Err("Couldn't verify the system login setting.".to_string())
        };
        if let Err(err) = save {
            let rollback_target = prev_effective.unwrap_or(prev_autostart);
            if rollback_target != enabled {
                let _ = apply_os_autostart(rollback_target);
            }
            let observed = detect_os_autostart_enabled();
            lock_unpoisoned(&st.effective_os).launch_at_login = observed;
            if observed != Some(rollback_target) {
                return Err("Couldn't restore the system login setting. Check your login items.".into());
            }
            return Err(err);
        }

        *write_unpoisoned(&st.prefs) = candidate;
        lock_unpoisoned(&st.effective_os).launch_at_login = Some(enabled);
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn configure_relay(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    url: Option<String>,
    token: Option<String>,
    clear_token: Option<bool>,
) -> Result<(), String> {
    let clean_url = url.map(|u| u.trim().to_string()).filter(|u| !u.is_empty());
    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        let _writer = lock_unpoisoned(&state.prefs_writer);
        let mut candidate = read_unpoisoned(&state.prefs).clone();
        if let Some(reason) = clean_url
            .as_deref()
            .and_then(unisync_core::insecure_relay_reason)
        {
            // An address saved before this rule keeps working until it is changed.
            if candidate.relay_url != clean_url {
                return Err(reason.to_string());
            }
        }
        let next_token =
            resolve_relay_token_update(candidate.relay_token.clone(), token, clear_token);
        if clear_token == Some(true) {
            candidate.relay_credential = None;
        } else if let Some(value) = next_token.as_deref() {
            if next_token != candidate.relay_token || candidate.relay_credential.is_none() {
                candidate.relay_credential =
                    Some(relay_credentials::store(&state.data_dir, value)?);
            }
        }
        candidate.relay_url = clean_url;
        candidate.relay_token = next_token;
        write_desktop_prefs_to_dir(&state.data_dir, &candidate)?;
        state
            .engine
            .configure_relay(candidate.relay_url.clone(), candidate.relay_token.clone());
        *write_unpoisoned(&state.prefs) = candidate;
        Ok::<_, String>(())
    })
    .await
    .map_err(|err| err.to_string())??;
    let _ = app.emit("unisync://changed", ());
    Ok(())
}

#[tauri::command]
async fn export_backup(
    window: tauri::WebviewWindow,
    state: State<'_, Arc<AppState>>,
    path: String,
    passphrase: String,
) -> Result<Vec<unisync_core::backup::BackupSkippedItem>, String> {
    let selected_path = chosen_local_path(&window, &path)?;
    let destination = selected_path.clone();
    let engine = state.engine.clone();
    let skipped = tokio::task::spawn_blocking(move || {
        let report = engine
            .export_backup_with_report(
                &passphrase,
                unisync_core::backup::DEFAULT_BACKUP_PAYLOAD_LIMIT,
            )
            .map_err(|e| e.to_string())?;
        write_prefs_file(&destination, &report.value)?;
        Ok::<_, String>(report.skipped)
    })
    .await
    .map_err(|e| e.to_string())??;
    forget_local_selections(&state, &[selected_path]);
    Ok(skipped)
}

#[tauri::command]
async fn import_backup(
    window: tauri::WebviewWindow,
    state: State<'_, Arc<AppState>>,
    path: String,
    passphrase: String,
) -> Result<serde_json::Value, String> {
    let selected_path = chosen_local_path(&window, &path)?;
    let source = selected_path.clone();
    let engine = state.engine.clone();
    let imported = tokio::task::spawn_blocking(move || {
        let bytes = std::fs::read(source).map_err(|e| e.to_string())?;
        let report = engine
            .import_backup_with_report(&bytes, &passphrase)
            .map_err(|e| e.to_string())?;
        Ok::<_, String>(
            serde_json::json!({ "imported": report.value, "skipped": report.skipped }),
        )
    })
    .await
    .map_err(|e| e.to_string())??;
    forget_local_selections(&state, &[selected_path]);
    Ok(imported)
}

#[tauri::command]
fn hide_picker(app: AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.hide();
    }
}

/// Detaches the engine's remote host delegate on a dedicated background thread so Tauri's
/// main UI thread never blocks waiting on `UniSyncEngine`'s `remote_control.host` mutex while
/// an in-flight remote operation may be waiting on a main-thread dispatch.
pub(crate) fn detach_remote_host_delegate_async(
    engine: Arc<UniSyncEngine>,
) -> std::thread::JoinHandle<()> {
    let engine_for_named = Arc::clone(&engine);
    std::thread::Builder::new()
        .name("unisync-detach-remote-host".into())
        .spawn(move || {
            engine_for_named.set_remote_host_delegate(None);
        })
        .unwrap_or_else(|_| {
            std::thread::spawn(move || {
                engine.set_remote_host_delegate(None);
            })
        })
}

fn request_desktop_exit(app: &AppHandle) {
    let Some(state) = app
        .try_state::<Arc<AppState>>()
        .map(|state| state.inner().clone())
    else {
        app.exit(0);
        return;
    };
    if state.quit_requested.swap(true, Ordering::AcqRel) {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Ok(_guard) =
            tokio::time::timeout(Duration::from_secs(3), state.paste_lock.lock()).await
        {
            let state = state.clone();
            let _ = tokio::task::spawn_blocking(move || clear_otps_on_quit(&state)).await;
        }
        let main = app.clone();
        if app
            .run_on_main_thread(move || {
                shutdown_app_services(&main);
                main.exit(0);
            })
            .is_err()
        {
            shutdown_app_services(&app);
            app.exit(0);
        }
    });
}

fn shutdown_app_services(app: &AppHandle) {
    let Some(st) = app.try_state::<Arc<AppState>>() else {
        return;
    };
    if st.shutting_down.swap(true, Ordering::SeqCst) {
        return;
    }
    // Detach the remote host delegate off the main thread AFTER setting `shutting_down` so
    // an in-flight remote operation holding `remote_control.host` cannot deadlock with Quit.
    let _ = detach_remote_host_delegate_async(Arc::clone(&st.engine));
    st.auto_sync.shutdown();
    hotkeys::unregister_all_hotkeys(app);
    for handle in lock_unpoisoned(&st.background_tasks).drain(..) {
        handle.abort();
    }
    st.tray_refresh_notify.notify_waiters();
    st.ambient_hud_notify.notify_waiters();
    clear_otps_on_quit(&st);
    #[cfg(windows)]
    drop(lock_unpoisoned(&st.foreground_tracker).take());
    let overlay_ipc = lock_unpoisoned(&st.overlay_ipc).take();
    if let Some(mut overlay_ipc) = overlay_ipc {
        overlay_ipc.stop();
    }
    let wake = lock_unpoisoned(&st.wake_listener).take();
    if let Some(mut wake) = wake {
        wake.stop();
    }
    let srv = lock_unpoisoned(&st.mcp_server).take();
    if let Some(srv) = srv {
        st.mcp_running.store(false, Ordering::Release);
        srv.shutdown();
    }
    #[cfg(windows)]
    {
        let watcher = lock_unpoisoned(&st.notification_watcher).take();
        drop(watcher);
        let svc = lock_unpoisoned(&st.clipboard).take();
        if let Some(svc) = svc {
            svc.stop();
        }
    }
    #[cfg(target_os = "macos")]
    {
        let watcher = lock_unpoisoned(&st.mac_messages_watcher).take();
        drop(watcher);
        let clipboard = lock_unpoisoned(&st.mac_clipboard).take();
        drop(clipboard);
    }
    #[cfg(target_os = "linux")]
    {
        let clipboard = lock_unpoisoned(&st.linux_clipboard).take();
        drop(clipboard);
    }
    let owner_ipc = lock_unpoisoned(&st.owner_ipc).take();
    drop(owner_ipc);
    st.engine.shutdown();
    if let Err(err) = st.engine.checkpoint_wal() {
        warn!("SQLite WAL checkpoint during shutdown failed: {err}");
    }
    #[cfg(target_os = "macos")]
    {
        let activity_guard = lock_unpoisoned(&st.mac_background_activity).take();
        if let Some(guard) = activity_guard {
            let _ = guard.release();
        }
    }
    let data_owner = lock_unpoisoned(&st.data_owner).take();
    drop(data_owner);
}

#[cfg(target_os = "macos")]
fn build_macos_secret_vault(data_dir: &Path) -> Arc<dyn unisync_core::SecretVault> {
    use unisync_core::{PlatformSecretVault, SecretVault};
    use unisync_platform_macos::KeychainSecretVault;

    let vault = if std::env::var_os("UNISYNC_DATA_DIR").is_some_and(|path| !path.is_empty()) {
        // Isolate custom/QA data directories into distinct Keychain accounts so they never
        // overwrite the user's primary UniSync Keychain identity.
        let canonical =
            std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
        let mut fnv: u64 = 0xcbf29ce484222325;
        for byte in canonical.to_string_lossy().as_bytes() {
            fnv ^= u64::from(*byte);
            fnv = fnv.wrapping_mul(0x100000001b3);
        }
        KeychainSecretVault::with_service_and_account(
            KeychainSecretVault::DEFAULT_SERVICE,
            format!("device-identity-{fnv:016x}"),
        )
    } else {
        KeychainSecretVault::new()
    };

    let legacy_path = data_dir.join("identity.vault");
    if legacy_path.exists() {
        match vault.load_secrets() {
            Ok(None) => {
                let legacy = PlatformSecretVault::new(legacy_path.clone());
                match legacy.load_secrets() {
                    Ok(Some(secrets)) => {
                        if let Err(err) = vault.save_secrets(&secrets) {
                            warn!(
                                "failed migrating legacy identity.vault to macOS Keychain: {err}"
                            );
                        } else if matches!(vault.load_secrets(), Ok(Some(_))) {
                            let backup = data_dir.join("identity.vault.migrated");
                            if std::fs::rename(&legacy_path, &backup).is_ok() {
                                let _ = std::fs::remove_file(&backup);
                            }
                            info!("migrated legacy identity.vault into macOS Keychain");
                        }
                    }
                    Ok(None) => {}
                    Err(err) => {
                        warn!(
                            "failed reading legacy identity.vault during Keychain migration: {err}"
                        );
                    }
                }
            }
            Ok(Some(_)) => {}
            Err(err) => {
                warn!(
                    "macOS Keychain unavailable during startup check ({err}); falling back to file vault"
                );
                return Arc::new(PlatformSecretVault::new(legacy_path));
            }
        }
    }
    Arc::new(vault)
}

fn is_password_manager_record(rec: &PasteRecord) -> bool {
    let app_text = format!(
        "{} {}",
        rec.source_app_id.as_deref().unwrap_or(""),
        rec.source_app_name.as_deref().unwrap_or("")
    )
    .to_ascii_lowercase();
    const VAULTS: &[&str] = &[
        "1password",
        "bitwarden",
        "keepass",
        "keepassxc",
        "keychain",
        "dashlane",
        "lastpass",
        "protonpass",
        "proton pass",
        "enpass",
        "keeper",
    ];
    VAULTS.iter().any(|v| app_text.contains(v))
}

fn is_main_window_inactive(app: &AppHandle) -> bool {
    app.get_webview_window(overlay_windows::MAIN_WINDOW_LABEL)
        .is_none_or(|win| {
            win.is_visible().ok() == Some(false) || win.is_minimized().ok() == Some(true)
        })
}

fn visible_auxiliary_window_labels(app: &AppHandle) -> Vec<&'static str> {
    event_pump::AUXILIARY_WINDOW_LABELS
        .iter()
        .copied()
        .filter(|label| {
            app.get_webview_window(label)
                .is_some_and(|win| win.is_visible().unwrap_or(false))
        })
        .collect()
}

fn emit_or_defer_changed_on_main(app: &AppHandle, state: &Arc<AppState>) {
    let main_inactive = is_main_window_inactive(app);
    let visible_aux = visible_auxiliary_window_labels(app);
    state
        .pending_ui_refresh
        .store(main_inactive, Ordering::Release);
    // Existing frontend listeners use EventTarget::Any, so one emission reaches every
    // subscriber. Keep the event contract and avoid repeating it for each visible window.
    match event_pump::changed_emission_plan(main_inactive, &visible_aux) {
        event_pump::ChangedEmissionPlan::EmitGlobal => {
            let _ = app.emit("unisync://changed", ());
        }
        event_pump::ChangedEmissionPlan::DeferMainAndEmitVisibleOverlays(labels) => {
            if !labels.is_empty() {
                let _ = app.emit("unisync://changed", ());
            }
        }
    }
}

fn emit_changed_immediate_on_main(app: &AppHandle, state: &Arc<AppState>) {
    emit_or_defer_changed_on_main(app, state);
}

fn schedule_changed_dispatch(app: &AppHandle, state: &Arc<AppState>, immediate: bool) {
    if state.shutting_down.load(Ordering::Acquire) {
        return;
    }
    if !state.changed_dispatch.request(immediate) {
        return;
    }
    let app_for_main = app.clone();
    let state_for_main = Arc::clone(state);
    if app
        .run_on_main_thread(move || {
            let force_immediate = state_for_main.changed_dispatch.take_on_main_thread();
            if state_for_main.shutting_down.load(Ordering::Acquire) {
                return;
            }
            if force_immediate {
                emit_changed_immediate_on_main(&app_for_main, &state_for_main);
            } else {
                emit_or_defer_changed_on_main(&app_for_main, &state_for_main);
            }
        })
        .is_err()
    {
        state.changed_dispatch.clear_queued_on_dispatch_error();
    }
}

#[derive(Clone)]
struct TauriEventPumpSink {
    app: AppHandle,
    state: Arc<AppState>,
    transfer_receipts_since_ms: u64,
}

async fn supervise_event_pump(
    receiver: tokio::sync::broadcast::Receiver<unisync_core::EngineEvent>,
    sink: TauriEventPumpSink,
) {
    let mut receiver = receiver;
    let mut task = tokio::task::JoinSet::new();
    while !sink.state.shutting_down.load(Ordering::Acquire) {
        task.spawn(event_pump::run_engine_event_pump(
            receiver,
            Arc::clone(&sink.state.shutting_down),
            CHANGED_DEBOUNCE,
            TRANSFER_PROGRESS_THROTTLE,
            sink.clone(),
        ));
        match task.join_next().await {
            Some(Err(error)) if error.is_panic() => {
                warn!("Desktop engine event pump stopped unexpectedly; resubscribing");
                let data_dir = sink.state.data_dir.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    startup::append_diagnostic(&data_dir, "Desktop engine event pump restarted.")
                })
                .await;
                receiver = sink.state.engine.subscribe();
                schedule_changed_dispatch(&sink.app, &sink.state, true);
                sink.state.request_tray_refresh();
                sink.state.request_ambient_hud_sync();
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            _ => break,
        }
    }
}

impl event_pump::EventPumpSink for TauriEventPumpSink {
    fn is_tracked_otp(&self, item_id: Uuid) -> bool {
        lock_unpoisoned(&self.state.tracked_clipboard_otps)
            .tracked_ids()
            .contains(&item_id)
    }

    async fn capture_reconciliation_snapshot(
        &self,
        mut seen_otp_ids: HashSet<Uuid>,
    ) -> event_pump::LiveReconciliationSnapshot {
        let engine = Arc::clone(&self.state.engine);
        seen_otp_ids.extend(lock_unpoisoned(&self.state.tracked_clipboard_otps).tracked_ids());
        let dismissed_ids = lock_unpoisoned(&self.state.hud_dismissed_otp_ids).clone();
        let dismissed_fallback = dismissed_ids.clone();
        tokio::task::spawn_blocking(move || {
            event_pump::LiveReconciliationSnapshot::capture(&engine, seen_otp_ids, dismissed_ids)
        })
        .await
        .unwrap_or_else(|_| {
            event_pump::LiveReconciliationSnapshot::capture(
                &self.state.engine,
                HashSet::new(),
                dismissed_fallback,
            )
        })
    }

    fn on_otp_received(
        &self,
        record: PasteRecord,
        origin_device_name: String,
        allow_auto_copy: bool,
    ) {
        if !self.state.engine.otp_config().enabled {
            return;
        }
        self.state
            .enqueue_otp_clipboard_work(OtpClipboardWork::IncomingOtp {
                item_id: record.id,
                origin_device_name,
                allow_auto_copy,
            });
    }

    fn on_otp_expired(&self, item_id: Uuid, is_otp: bool) {
        if !is_otp {
            return;
        }
        self.state
            .enqueue_otp_clipboard_work(OtpClipboardWork::ClearExpired {
                item_id,
                fallback_codes: Vec::new(),
            });
        let _ = self.app.emit(
            "otp-expired",
            OtpExpiredEventDto {
                item_id: item_id.to_string(),
                is_otp,
            },
        );
    }

    fn on_otp_mutated(&self, item_id: Uuid, clear_and_emit_expired: bool) {
        if clear_and_emit_expired {
            self.state
                .enqueue_otp_clipboard_work(OtpClipboardWork::ClearExpired {
                    item_id,
                    fallback_codes: Vec::new(),
                });
            let _ = self.app.emit(
                "otp-expired",
                OtpExpiredEventDto {
                    item_id: item_id.to_string(),
                    is_otp: true,
                },
            );
        }
    }

    fn on_remote_paste_received(&self, record: PasteRecord) {
        let name = self.state.peer_name_for(record.updated_hlc.node_id);
        let is_otp = record.otp_info.is_some();
        let preview = if self.state.overlays.content_hidden() {
            String::new()
        } else {
            match record.primary_type {
                PasteType::Image => "Image".into(),
                PasteType::File => record.plain_text_preview().unwrap_or_else(|| "File".into()),
                _ => record.plain_text_preview().unwrap_or_default(),
            }
        };
        let short: String = preview
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(80)
            .collect();
        let arrival = ItemArrived {
            item_id: record.id.to_string(),
            origin_device_name: name.clone(),
            primary_type: format!("{:?}", record.primary_type),
            preview: short.clone(),
        };
        if !is_otp {
            let _ = self.app.emit("unisync://item-arrived", arrival);
            if read_unpoisoned(&self.state.prefs).incoming_sync_toasts {
                let _ = self.app.emit(
                    "unisync://remote-toast",
                    if short.is_empty() {
                        format!("Synced from {name}")
                    } else {
                        format!("Synced from {name}: {short}")
                    },
                );
            }
        }
    }

    fn on_local_paste_captured(&self, record: PasteRecord) {
        if self
            .state
            .overlays
            .with_paste_stack(|stack| stack.is_armed())
        {
            let concealed = is_password_manager_record(&record);
            let now = paste_stack::now_unix_ms();
            let origin = self.state.peer_name_for(record.origin_device_id);
            let (entry, meta) = paste_stack::paste_entry_from_record(&record, origin, now, concealed);
            let updated_dto = self.state.overlays.with_paste_stack(|stack| {
                if matches!(
                    stack.enqueue_from_live_capture_with_meta(entry, meta, now),
                    paste_stack::EnqueueOutcome::Enqueued { .. }
                ) {
                    Some(stack.to_state_dto(now))
                } else {
                    None
                }
            });
            if let Some(dto) = updated_dto {
                overlay_windows::emit_paste_stack_changed(&self.app, &dto);
                self.state.request_ambient_hud_sync();
            }
        }
    }

    fn on_transfer_updated(&self, snap: TransferSnapshot) {
        let dto = FileTransferDto::from(&snap);
        let save_dir = snap.save_dir.as_ref().filter(|_| {
            snap.direction == TransferDirection::Incoming
                && snap.status == TransferStatus::Completed
                && !snap.saved_paths.is_empty()
                && snap.updated_at_ms >= self.transfer_receipts_since_ms
        });
        let Some(save_dir) = save_dir.cloned() else {
            let _ = self.app.emit("unisync://transfer", dto);
            return;
        };
        let app = self.app.clone();
        let dir = self.state.data_dir.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let mut could_not_mark = false;
            for path in &snap.saved_paths {
                // A file may have been moved or replaced between completion and lag recovery.
                if !path.symlink_metadata().is_ok_and(|metadata| metadata.is_file()) {
                    continue;
                }
                let validated = native_security::validate_local_path_in_roots(
                    &path.to_string_lossy(),
                    std::slice::from_ref(&save_dir),
                    &[],
                );
                if validated.is_ok_and(|path| file_actions::mark_received(&path).is_err()) {
                    could_not_mark = true;
                }
            }
            if could_not_mark {
                let _ = startup::append_diagnostic(
                    &dir,
                    "Could not attach the downloaded-file marker to some received files.",
                );
            }
            let _ = app.emit("unisync://transfer", dto);
        });
    }

    fn team_batch(&self) -> &event_pump::TeamOfferBatch {
        &self.state.team_offer_batch
    }

    fn pending_team_offers(&self) -> Vec<unisync_core::TeamArrivalOfferSnapshot> {
        self.state.engine.list_pending_team_offers()
    }

    async fn replay_team_offers(&self, ids: Vec<Uuid>) {
        let sink = self.clone();
        if tokio::task::spawn_blocking(move || {
            sink.team_batch().replay(
                ids,
                || sink.pending_team_offers(),
                |offer| event_pump::team_offer_awaits_consent(&sink.state.engine, offer),
                |offer| sink.on_team_offer_arrived(offer),
            );
        })
        .await
        .is_err()
        {
            tracing::warn!("Team notification replay worker stopped unexpectedly");
        }
    }

    fn on_team_offer_arrived(&self, offer: unisync_core::TeamArrivalOfferSnapshot) {
        let dto = v5_commands::team::team_arrival_offer_to_dto(offer);
        let _ = self.app.emit(v5_commands::dtos::EVENT_TEAM_OFFER, &dto);
    }

    fn on_team_receipt_updated(&self, receipt: unisync_core::TeamDispatchBatchReceipt) {
        let dto = v5_commands::team::team_batch_receipt_to_dto(receipt);
        let _ = self.app.emit(v5_commands::dtos::EVENT_TEAM_RECEIPT, &dto);
    }

    fn on_spaces_changed(&self, spaces_state: unisync_core::SpacesState) {
        let dto = v5_commands::spaces::spaces_state_to_dto(spaces_state);
        let _ = self.app.emit(v5_commands::dtos::EVENT_SPACES_CHANGED, &dto);
    }

    fn on_teams_changed(&self) {
        let _ = self.app.emit("unisync://teams-changed", ());
    }

    fn on_peer_discovery_changed(&self) {
        let _ = self.app.emit("unisync://peer-discovery-changed", ());
        schedule_changed_dispatch(&self.app, &self.state, false);
    }

    fn on_sync_ambient_hud(&self) {
        self.state.request_ambient_hud_sync();
    }

    fn on_refresh_tray(&self) {
        self.state.request_tray_refresh();
    }

    fn on_emit_presence_lag(&self, skipped: u64) {
        let _ = self.app.emit("unisync://presence-lag", skipped);
    }

    fn on_emit_changed_debounced(&self) {
        schedule_changed_dispatch(&self.app, &self.state, false);
    }

    fn on_emit_changed_immediate(&self) {
        schedule_changed_dispatch(&self.app, &self.state, true);
    }

    fn on_channel_closed(&self, expected_shutdown: bool) {
        if !expected_shutdown {
            warn!("Desktop event subscription closed unexpectedly");
        }
    }
}

pub fn run() {
    hotkeys::mark_main_thread();

    let data_dir = std::env::var_os("UNISYNC_DATA_DIR")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            ProjectDirs::from("org", "unisync", "UniSync")
                .map(|d| d.data_local_dir().to_path_buf())
        })
        .unwrap_or_else(|| PathBuf::from(".unisync-data"));
    startup::init_diagnostics(data_dir.clone());
    if let Err(error) = std::fs::create_dir_all(&data_dir) {
        startup::fail(
            &data_dir,
            &format!("Unable to create the UniSync data folder: {error}"),
        );
    }

    let cli_overlay_action = parse_cli_overlay_action_from_args(std::env::args());

    // Single-instance check before creating the WebView: if another desktop instance already
    // owns this data directory (e.g. minimized in the tray), dispatch any Wayland/CLI overlay
    // trigger (`stack` / `shelf` / `paste-next`) or wake & focus it cleanly and exit.
    let preacquired_owner = match unisync_presence::try_acquire_data_dir(&data_dir, "desktop") {
        Ok(guard) => guard,
        Err(unisync_presence::AcquireError::Busy { role, .. }) if role == "desktop" => {
            if let Some(ref action) = cli_overlay_action {
                if try_send_overlay_ipc_action(&data_dir, action) {
                    info!(
                        action = action.as_command_str(),
                        "dispatched overlay trigger to already-running UniSync desktop instance"
                    );
                    return;
                }
            }
            if native_security::try_wake_existing_desktop(&data_dir) {
                info!("focused already-running UniSync desktop instance");
                return;
            }
            startup::fail(
                &data_dir,
                "Another UniSync desktop instance holds the data folder and did not respond. Close that instance and start UniSync again.",
            );
        }
        Err(error) => startup::fail(
            &data_dir,
            &format!("The UniSync data folder is unavailable: {error}. If the CLI daemon is running, stop it and try again."),
        ),
    };

    let (mut prefs, damaged_settings) =
        load_desktop_prefs(&data_dir).unwrap_or_else(|reason| startup::fail(&data_dir, &reason));
    let mut startup_notices = Vec::new();
    if let Some(recovery) = damaged_settings.as_ref().filter(|recovery| recovery.new_backup) {
        let notice = format!(
            "UniSync recovered from damaged settings. Clipboard capture and automatic sync are paused. A copy of the original settings is at {}.",
            recovery.backup_path.display()
        );
        let _ = startup::append_diagnostic(&data_dir, &notice);
        startup_notices.push(notice);
    }

    if let Err(reason) = restore_relay_credential(&data_dir, &mut prefs, damaged_settings.is_some())
    {
        let _ = startup::append_diagnostic(&data_dir, &reason);
        startup_notices.push(reason);
    }

    let device_name = prefs
        .device_name
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(detect_os_device_name);

    let platform = if cfg!(target_os = "macos") {
        PlatformKind::MacOs
    } else if cfg!(windows) {
        PlatformKind::Windows
    } else {
        PlatformKind::Linux
    };

    let dl_dir = prefs
        .download_dir
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| default_download_dir(&data_dir));

    let mut cfg = EngineConfig::default_for(data_dir.clone(), device_name, platform);
    if let Some(address) = std::env::var_os("UNISYNC_BIND_ADDR") {
        cfg.bind_addr = address.to_string_lossy().parse().unwrap_or_else(|_| {
            startup::fail(
                &data_dir,
                "UNISYNC_BIND_ADDR must contain a valid IP address and port.",
            )
        });
    }
    cfg.relay_url = prefs.relay_url.clone();
    cfg.relay_token = prefs.relay_token.clone();
    cfg.download_dir = dl_dir;
    cfg.auto_accept_file_transfers = prefs.auto_accept_files;
    cfg.url_previews_enabled = prefs.url_previews_enabled;
    cfg.media_ttl_ms = (prefs.media_ttl_days.clamp(1, 365) as u64) * 24 * 60 * 60 * 1000;
    cfg.max_storage_bytes = (prefs.max_storage_mb.clamp(128, 102_400) as u64) * 1024 * 1024;
    cfg.privacy = PrivacyPolicyConfig {
        capture_enabled: prefs.setup_completed && prefs.capture_enabled,
        excluded_app_ids: Vec::new(),
        excluded_app_substrings: prefs.excluded_apps.clone(),
    };
    #[cfg(target_os = "macos")]
    {
        cfg.secret_vault = Some(build_macos_secret_vault(&data_dir));
    }

    let log_dir = data_dir.clone();
    let setup = {
        let data_owner = preacquired_owner;
        move |app: &mut tauri::App| -> Result<(), Box<dyn std::error::Error>> {
            hotkeys::mark_main_thread();
            let handle = app.handle().clone();
            #[cfg(windows)]
            {
                let power_report = disable_process_power_throttling();
                if power_report.is_disabled() {
                    info!(
                        status = power_report.status.as_str(),
                        "Windows EcoQoS / ProcessPowerThrottling opt-out active: {}",
                        power_report.detail
                    );
                } else {
                    warn!(
                        status = power_report.status.as_str(),
                        win32_error = ?power_report.win32_error,
                        "Windows EcoQoS / ProcessPowerThrottling opt-out skipped (non-fatal): {}",
                        power_report.detail
                    );
                }
            }
            let transfer_receipts_since_ms = paste_stack::now_unix_ms() as u64;
            let engine = tauri::async_runtime::block_on(UniSyncEngine::start(cfg))
                .map_err(|e| format!("failed to start UniSyncEngine: {e}"))?;
            let event_receiver = engine.subscribe();
            #[cfg(target_os = "macos")]
            let mac_background_activity = {
                let guard =
                    BackgroundActivityGuard::begin("UniSync continuous background sync");
                if guard.is_active() {
                    info!(
                        handle = guard.handle(),
                        "macOS App Nap background activity assertion active"
                    );
                } else {
                    warn!(
                        "macOS App Nap background activity assertion returned inactive handle"
                    );
                }
                Some(guard)
            };
            let cli_overlay_handle = handle.clone();
            let cli_overlay_handler: unisync_cli::OverlayHandler = Arc::new(move |trigger| {
                let action = match trigger {
                    unisync_cli::OverlayTrigger::Stack => {
                        overlay_windows::OwnerIpcOverlayAction::OpenCopiedStack
                    }
                    unisync_cli::OverlayTrigger::Shelf => {
                        overlay_windows::OwnerIpcOverlayAction::OpenQuickShelf
                    }
                    unisync_cli::OverlayTrigger::PasteNext => {
                        overlay_windows::OwnerIpcOverlayAction::PasteStackNext
                    }
                };
                dispatch_owner_ipc_action(&cli_overlay_handle, action);
                Ok(())
            });
            let owner_ipc = tauri::async_runtime::block_on(
                unisync_cli::serve_owner_ipc_with_overlay_handler(
                    engine.clone(),
                    &data_dir,
                    cli_overlay_handler,
                ),
            )
            .map_err(|error| format!("failed to publish the CLI endpoint: {error}"))?;

            if !prefs.setup_completed && engine.active_members().len() > 1 {
                prefs.setup_completed = true;
                engine.update_privacy_config(PrivacyPolicyConfig {
                    capture_enabled: prefs.capture_enabled,
                    excluded_app_ids: Vec::new(),
                    excluded_app_substrings: prefs.excluded_apps.clone(),
                });
            }

            let init_policy = PrivacyPolicyConfig {
                capture_enabled: prefs.setup_completed && prefs.capture_enabled,
                excluded_app_ids: Vec::new(),
                excluded_app_substrings: prefs.excluded_apps.clone(),
            };

            #[cfg(target_os = "macos")]
            if prefs.auto_check_updates
                && effective_update_feed_url(None) == default_feed_url()
                && is_native_sparkle_available()
            {
                let _ = start_native_sparkle();
            }
            #[cfg(windows)]
            let clipboard_service = {
                let staging = data_dir.join("staging");
                let eng_clone = engine.clone();
                let automatic_sync = prefs.automatic_clipboard_sync;
                let win_policy = init_policy.clone();
                match tauri::async_runtime::block_on(async move {
                    WindowsClipboardService::start_with_policy(
                        eng_clone,
                        staging,
                        win_policy,
                        automatic_sync,
                    )
                }) {
                    Ok(svc) => Some(svc),
                    Err(e) => {
                        warn!("WindowsClipboardService failed to start: {e}");
                        None
                    }
                }
            };

            #[cfg(target_os = "macos")]
            let mac_clipboard_service = {
                let staging = data_dir.join("staging");
                let eng_clone = engine.clone();
                let automatic_sync = prefs.automatic_clipboard_sync;
                let mac_policy = init_policy.clone();
                match tauri::async_runtime::block_on(async move {
                    MacosClipboardService::start_with_staging_and_automatic_sync(
                        eng_clone,
                        staging,
                        automatic_sync,
                    )
                }) {
                    Ok(svc) => {
                        svc.set_privacy_policy(mac_policy);
                        Some(Arc::new(svc))
                    }
                    Err(e) => {
                        warn!("MacosClipboardService failed to start: {e}");
                        None
                    }
                }
            };

            #[cfg(target_os = "linux")]
            let linux_clipboard_service = {
                unisync_platform_linux::set_wayland_capture_unknown_source(
                    prefs.wayland_capture_unknown_source,
                );
                let staging = data_dir.join("staging");
                let eng_clone = engine.clone();
                let automatic_sync = prefs.automatic_clipboard_sync;
                let linux_policy = init_policy.clone();
                match tauri::async_runtime::block_on(async move {
                    LinuxClipboardService::start_with_automatic_sync(
                        eng_clone,
                        staging,
                        linux_policy,
                        automatic_sync,
                    )
                }) {
                    Ok(svc) => Some(Arc::new(svc)),
                    Err(e) => {
                        warn!("LinuxClipboardService failed to start: {e}");
                        None
                    }
                }
            };
            #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
            let _ = init_policy;

            let wake_handle = handle.clone();
            let wake_data_dir = data_dir.clone();
            let wake_listener = match tauri::async_runtime::block_on(async move {
                native_security::WakeListener::start(&wake_data_dir, move || {
                    show_standard_window(&wake_handle, false, None);
                })
                .await
            }) {
                Ok(listener) => Some(listener),
                Err(error) => {
                    warn!("failed starting single-instance wake listener: {error}");
                    None
                }
            };

            let overlay_ipc_handle = handle.clone();
            let overlay_ipc_data_dir = data_dir.clone();
            let overlay_ipc = match tauri::async_runtime::block_on(async move {
                OverlayTriggerListener::start(&overlay_ipc_data_dir, move |action| {
                    dispatch_owner_ipc_action(&overlay_ipc_handle, action);
                })
                .await
            }) {
                Ok(listener) => Some(listener),
                Err(error) => {
                    warn!("failed starting Wayland/CLI overlay trigger listener: {error}");
                    None
                }
            };

            let plugins_dir = data_dir.join("plugins");
            let _ = std::fs::create_dir_all(&plugins_dir);
            let plugin_host = PluginHost::new(plugins_dir, data_dir.join("plugin_approvals.json"));

            let shutting_down = Arc::new(AtomicBool::new(false));
            let detected_autostart = detect_os_autostart_enabled();
            if let Some(os_enabled) = detected_autostart {
                if os_enabled != prefs.autostart {
                    warn!(
                        configured = prefs.autostart,
                        effective = os_enabled,
                        "OS launch-at-login registration differs from configured desktop preference"
                    );
                }
            }

            #[cfg(windows)]
            let clipboard_watcher_ready = clipboard_service.is_some();
            #[cfg(target_os = "macos")]
            let clipboard_watcher_ready = mac_clipboard_service.is_some();
            #[cfg(target_os = "linux")]
            let clipboard_watcher_ready = linux_clipboard_service.is_some();
            #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
            let clipboard_watcher_ready = false;

            let (auto_sync_tx, auto_sync_rx) =
                std::sync::mpsc::channel::<remote_host::AutoSyncWorkerMsg>();
            let auto_sync_applier = Arc::new(remote_host::ChannelAutoSyncApplier::new(
                auto_sync_tx,
                Arc::clone(&shutting_down),
            ));
            let auto_sync = Arc::new(remote_host::AutoSyncCoordinator::new(
                clipboard_watcher_ready.then_some(prefs.automatic_clipboard_sync),
                Arc::clone(&shutting_down),
                auto_sync_applier,
            ));

            let tray_refresh_notify = Arc::new(tokio::sync::Notify::new());
            let ambient_hud_notify = Arc::new(tokio::sync::Notify::new());
            let (otp_clipboard_tx, mut otp_clipboard_rx) =
                tokio::sync::mpsc::unbounded_channel::<OtpClipboardWork>();

            let app_state = Arc::new(AppState {
                engine: engine.clone(),
                data_dir: data_dir.clone(),
                data_owner: Mutex::new(Some(data_owner)),
                owner_ipc: Mutex::new(Some(owner_ipc)),
                wake_listener: Mutex::new(wake_listener),
                overlay_ipc: Mutex::new(overlay_ipc),
                background_tasks: Mutex::new(Vec::new()),
                tray_handles: Arc::new(Mutex::new(None)),
                tray_refresh_notify: Arc::clone(&tray_refresh_notify),
                ambient_hud_notify: Arc::clone(&ambient_hud_notify),
                changed_dispatch: Arc::new(event_pump::ChangedDispatchCoalescer::new()),
                otp_clipboard_tx,
                prefs: Arc::new(RwLock::new(prefs.clone())),
                prefs_writer: Arc::new(Mutex::new(())),
                paste_lock: tokio::sync::Mutex::new(()),
                text_edit_lock: tokio::sync::Mutex::new(()),
                plugin_host,
                mcp_server: Mutex::new(None),
                mcp_running: Arc::new(AtomicBool::new(false)),
                shutting_down: Arc::clone(&shutting_down),
                quit_requested: AtomicBool::new(false),
                hotkey_registered: Arc::new(AtomicBool::new(false)),
                effective_os: Arc::new(Mutex::new(remote_host::EffectiveOsSettings::new(
                    detected_autostart,
                    None,
                ))),
                auto_sync,
                pending_ui_refresh: AtomicBool::new(false),
                update_install_lock: Arc::new(tokio::sync::Mutex::new(())),
                recent_local_downloads: Mutex::new(VecDeque::new()),
                clip_send_staging: tokio::sync::RwLock::new(()),
                local_path_selections: Mutex::new(HashSet::new()),
                startup_notices: Mutex::new(startup_notices),
                last_external_paste_target: Mutex::new(None),
                #[cfg(windows)]
                foreground_tracker: Mutex::new(None),
                tracked_clipboard_otps: Mutex::new(otp_bridge::TrackedClipboardOtps::default()),
                otp_paste_grace_until: Arc::new(Mutex::new(HashMap::new())),
                hud_dismissed_otp_ids: Arc::new(Mutex::new(HashSet::new())),
                team_offer_batch: event_pump::TeamOfferBatch::default(),
                imap_running: AtomicBool::new(false),
                imap_last_error: Mutex::new(None),
                overlays: overlay_windows::OverlayRuntimeState::new(),
                #[cfg(windows)]
                clipboard: Mutex::new(clipboard_service),
                #[cfg(windows)]
                notification_watcher: Mutex::new(None),
                #[cfg(windows)]
                notification_status: Mutex::new(notification_access_status()),
                #[cfg(target_os = "macos")]
                mac_clipboard: Mutex::new(mac_clipboard_service),
                #[cfg(target_os = "macos")]
                mac_messages_watcher: Mutex::new(None),
                #[cfg(target_os = "macos")]
                mac_background_activity: Mutex::new(mac_background_activity),
                #[cfg(target_os = "linux")]
                linux_clipboard: Mutex::new(linux_clipboard_service),
            });

            // Single ordered worker applying ALL local and remote automatic-clipboard-sync
            // watcher updates synchronously on behalf of `app_state.auto_sync`.
            {
                let weak_state = Arc::downgrade(&app_state);
                let worker_shutting_down = Arc::clone(&app_state.shutting_down);
                if let Err(err) = std::thread::Builder::new()
                    .name("unisync-auto-sync-worker".into())
                    .spawn(move || {
                        remote_host::run_auto_sync_worker(
                            auto_sync_rx,
                            worker_shutting_down,
                            move |enabled| match weak_state.upgrade() {
                                None => Err(remote_host::AutoSyncError::ShuttingDown),
                                Some(st) => {
                                    if st.shutting_down.load(Ordering::Acquire) {
                                        Err(remote_host::AutoSyncError::ShuttingDown)
                                    } else {
                                        st.set_platform_automatic_clipboard_sync(enabled)
                                            .map_err(remote_host::AutoSyncError::ApplyFailed)
                                    }
                                }
                            },
                        );
                    })
                {
                    warn!("failed spawning clipboard auto-sync worker thread: {err}");
                }
            }

            // Start Windows WinRT UserNotificationListener watcher & saved opt-in IMAP watcher
            // when smart OTP sync is enabled.
            sync_windows_notification_watcher(&app_state);
            if app_state.engine.otp_config().enabled {
                match otp_bridge::load_sealed_imap_config(&data_dir) {
                    Ok(Some(saved_imap)) if saved_imap.enabled => {
                        match app_state.engine.start_imap_watcher(saved_imap) {
                            Ok(()) => {
                                app_state.imap_running.store(true, Ordering::Relaxed);
                                *lock_unpoisoned(&app_state.imap_last_error) = None;
                            }
                            Err(err) => {
                                warn!("failed starting saved IMAP OTP watcher: {err}");
                                app_state.imap_running.store(false, Ordering::Relaxed);
                                *lock_unpoisoned(&app_state.imap_last_error) =
                                    Some(err.to_string());
                            }
                        }
                    }
                    Ok(_) => {}
                    Err(err) => {
                        warn!("failed reading sealed IMAP OTP vault: {err}");
                        *lock_unpoisoned(&app_state.imap_last_error) = Some(err);
                    }
                }
            }

            // Periodic TTL garbage collector for `<data_dir>/staging/` materialized file bundles
            // (24h general bundles) plus dedicated `15m` drag-staging GC (`CD-15`).
            {
                let staging_root = data_dir.join("staging");
                let state = Arc::downgrade(&app_state);
                let gc_task = tauri::async_runtime::spawn(async move {
                    loop {
                        let root = staging_root.clone();
                        let state = state.clone();
                        let pruned = tokio::task::spawn_blocking(move || {
                            native_security::prune_stale_staging_dirs(&root, STAGING_TTL)
                                + state.upgrade().map_or(0, |state| clip_send::prune_staging(&state))
                        })
                        .await
                        .unwrap_or(0);
                        if pruned > 0 {
                            info!("pruned {pruned} expired staging entries");
                        }
                        tokio::time::sleep(STAGING_GC_INTERVAL).await;
                    }
                });
                let drag_gc_task = overlay_windows::spawn_drag_staging_gc_task(data_dir.clone());
                let mut tasks = lock_unpoisoned(&app_state.background_tasks);
                tasks.push(gc_task);
                tasks.push(drag_gc_task);
            }

            // Auto-start authenticated MCP server (sharing the live engine) if previously enabled
            if prefs.mcp_enabled {
                let st_mcp = app_state.clone();
                let mcp_task = tauri::async_runtime::spawn(async move {
                    match start_mcp_server_with_fallback(st_mcp.engine.clone(), &st_mcp.data_dir)
                        .await
                    {
                        Ok(srv) => {
                            let mut guard = lock_unpoisoned(&st_mcp.mcp_server);
                            let still_wanted = !st_mcp.shutting_down.load(Ordering::Acquire)
                                && read_unpoisoned(&st_mcp.prefs).mcp_enabled;
                            if guard.is_none() && still_wanted {
                                *guard = Some(srv);
                                st_mcp.mcp_running.store(true, Ordering::Release);
                            } else {
                                srv.shutdown();
                            }
                        }
                        Err(error) => {
                            warn!("failed auto-starting embedded MCP server: {error}");
                        }
                    }
                });
                lock_unpoisoned(&app_state.background_tasks).push(mcp_task);
            }

            // Coalesced off-main-thread Ambient HUD sync worker (never queries SQLite on the
            // GUI thread or blocks the engine event pump).
            {
                let hud_notify = Arc::clone(&ambient_hud_notify);
                let hud_handle = handle.clone();
                let weak_state = Arc::downgrade(&app_state);
                let hud_task = tauri::async_runtime::spawn(async move {
                    loop {
                        hud_notify.notified().await;
                        let Some(st) = weak_state.upgrade() else {
                            break;
                        };
                        if st.shutting_down.load(Ordering::Acquire) {
                            break;
                        }
                        let st_build = Arc::clone(&st);
                        let Ok(hud) =
                            tokio::task::spawn_blocking(move || build_ambient_hud_state(&st_build))
                                .await
                        else {
                            continue;
                        };
                        if st.shutting_down.load(Ordering::Acquire) {
                            break;
                        }
                        let _ =
                            overlay_windows::update_ambient_hud(&hud_handle, &st.overlays, &hud);
                    }
                });
                lock_unpoisoned(&app_state.background_tasks).push(hud_task);
            }

            // Strictly FIFO worker executing ephemeral OTP clipboard auto-copy & expiry auto-clear
            // off the broadcast event pump so OS clipboard contention never induces `RecvError::Lagged`.
            {
                let otp_handle = handle.clone();
                let weak_state = Arc::downgrade(&app_state);
                let otp_task = tauri::async_runtime::spawn(async move {
                    while let Some(work) = otp_clipboard_rx.recv().await {
                        let Some(st) = weak_state.upgrade() else {
                            break;
                        };
                        if st.shutting_down.load(Ordering::Acquire) {
                            break;
                        }
                        match work {
                            OtpClipboardWork::IncomingOtp {
                                item_id,
                                origin_device_name,
                                allow_auto_copy,
                            } => {
                                let st_copy = Arc::clone(&st);
                                let handle_emit = otp_handle.clone();
                                let outcome = execute_incoming_otp_work(
                                    &st.engine,
                                    &st.hud_dismissed_otp_ids,
                                    &st.paste_lock,
                                    &st.shutting_down,
                                    item_id,
                                    origin_device_name,
                                    allow_auto_copy,
                                    move |record| async move {
                                        write_ephemeral_otp_clipboard(&st_copy, &record)
                                            .await
                                            .map(|_| ())
                                    },
                                    move |payload| {
                                        let _ = handle_emit.emit("otp-arrival", &payload);
                                    },
                                )
                                .await;
                                st.request_ambient_hud_sync();
                                if matches!(outcome, IncomingOtpWorkOutcome::SkippedIneligible) {
                                    st.request_tray_refresh();
                                }
                            }
                            OtpClipboardWork::ClearExpired {
                                item_id,
                                fallback_codes,
                            } => {
                                clear_tracked_otp_clipboard(&st, item_id, fallback_codes).await;
                            }
                        }
                    }
                });
                lock_unpoisoned(&app_state.background_tasks).push(otp_task);
            }

            // Subscribe to engine events -> anti-lag pump, debounced UI refresh, throttled
            // transfer progress, non-focus-stealing arrivals, and coalesced tray/HUD sync.
            {
                let sink = TauriEventPumpSink {
                    app: handle.clone(),
                    state: app_state.clone(),
                    transfer_receipts_since_ms,
                };
                let ev_task =
                    tauri::async_runtime::spawn(supervise_event_pump(event_receiver, sink));
                lock_unpoisoned(&app_state.background_tasks).push(ev_task);
            }

            app.manage(app_state.clone());
            {
                use tauri_plugin_fs::FsExt;
                let state = Arc::downgrade(&app_state);
                app.fs_scope().listen(move |event| {
                    if let tauri::scope::fs::Event::PathAllowed(path) = event {
                        if let Some(state) = state.upgrade() {
                            remember_local_selection(&state, path);
                        }
                    }
                });
            }

            #[cfg(windows)]
            {
                *lock_unpoisoned(&app_state.foreground_tracker) =
                    paste_target::ForegroundTracker::start(&app_state);
                remember_external_paste_target(&handle);
            }

            // Graceful Unix signal handling (SIGTERM from launchd/systemd/kill, SIGINT from Ctrl+C)
            // so shutdown_app_services checkpoints SQLite WAL, closes iroh, and removes IPC/owner files.
            #[cfg(unix)]
            {
                let sig_handle = handle.clone();
                let sig_task = tauri::async_runtime::spawn(async move {
                    use tokio::signal::unix::{signal, SignalKind};
                    let mut sigterm = match signal(SignalKind::terminate()) {
                        Ok(s) => Some(s),
                        Err(err) => {
                            warn!("failed registering SIGTERM handler: {err}");
                            None
                        }
                    };
                    let mut sigint = match signal(SignalKind::interrupt()) {
                        Ok(s) => Some(s),
                        Err(err) => {
                            warn!("failed registering SIGINT handler: {err}");
                            None
                        }
                    };
                    if sigterm.is_none() && sigint.is_none() {
                        return;
                    }
                    let received = tokio::select! {
                        Some(_) = async {
                            match sigterm.as_mut() {
                                Some(s) => s.recv().await,
                                None => std::future::pending().await,
                            }
                        } => "SIGTERM",
                        Some(_) = async {
                            match sigint.as_mut() {
                                Some(s) => s.recv().await,
                                None => std::future::pending().await,
                            }
                        } => "SIGINT",
                        else => return,
                    };
                    info!("received {received}; initiating graceful UniSync Desktop shutdown");
                    request_desktop_exit(&sig_handle);
                });
                lock_unpoisoned(&app_state.background_tasks).push(sig_task);
            }

            // Register multi-action global shortcuts (`CD-01`–`CD-05`) with non-breaking migration
            // from legacy `DesktopPrefs.hotkey` (`copied_stack`, `quick_shelf`, `paste_next`, `main_window`).
            let effective_hotkeys = prefs.effective_hotkeys();
            let startup_hotkey_result = hotkeys::register_hotkey_prefs_on_main_thread(
                &handle,
                &effective_hotkeys,
                handle_hotkey_action,
            );
            match &startup_hotkey_result {
                Ok(report) => {
                    for (action, err) in &report.failed {
                        warn!(action = ?action, "failed registering global shortcut: {err}");
                    }
                }
                Err(e) => {
                    warn!("failed validating/registering global shortcuts: {e}");
                }
            }
            let (hotkey_ok, effective_hotkey_preset) = remote_host::evaluate_hotkey_registration(
                &effective_hotkeys,
                &startup_hotkey_result,
            );
            let mut notices = lock_unpoisoned(&app_state.startup_notices);
            match &startup_hotkey_result {
                Ok(report) => notices.extend(report.failed.iter().map(|(action, _)| {
                    format!("The {} shortcut could not be registered. Choose a new shortcut in Settings.", action.label())
                })),
                Err(_) => notices.push("Global shortcuts could not be registered. Check shortcut settings.".into()),
            }
            drop(notices);
            app_state.hotkey_registered.store(hotkey_ok, Ordering::Relaxed);
            lock_unpoisoned(&app_state.effective_os).hotkey_preset = effective_hotkey_preset;

            // Build dynamic system tray / menu bar icon
            let status_item = MenuItem::with_id(app, "status", "Starting…", false, None::<&str>)?;
            let sep1 = PredefinedMenuItem::separator(app)?;
            let show_item = MenuItem::with_id(app, "show", "Open UniSync", true, None::<&str>)?;
            let shelf_item =
                MenuItem::with_id(app, "quick_shelf", "Quick Shelf", true, None::<&str>)?;
            let stack_item =
                MenuItem::with_id(app, "copied_stack", "Copied Stack", true, None::<&str>)?;
            let capture_item = MenuItem::with_id(
                app,
                "capture",
                "Save the clipboard now",
                true,
                None::<&str>,
            )?;
            let toggle_capture_item = CheckMenuItem::with_id(
                app,
                "toggle_capture",
                "Save what I copy",
                true,
                prefs.setup_completed && prefs.capture_enabled,
                None::<&str>,
            )?;
            let toggle_auto_sync_item = CheckMenuItem::with_id(
                app,
                "toggle_auto_sync",
                "Sync automatically",
                true,
                prefs.automatic_clipboard_sync,
                None::<&str>,
            )?;
            let sep2 = PredefinedMenuItem::separator(app)?;
            let send_item =
                MenuItem::with_id(app, "send", "Transfers…", true, None::<&str>)?;
            let circle_item =
                MenuItem::with_id(app, "circle", "Add a device…", true, None::<&str>)?;
            let updates_item = MenuItem::with_id(
                app,
                "updates",
                "Check for updates…",
                true,
                None::<&str>,
            )?;
            let settings_item =
                MenuItem::with_id(app, "settings", "Settings…", true, None::<&str>)?;
            let sep3 = PredefinedMenuItem::separator(app)?;
            let quit_item = MenuItem::with_id(app, "quit", "Quit UniSync", true, None::<&str>)?;
            let menu = Menu::with_items(
                app,
                &[
                    &status_item,
                    &sep1,
                    &show_item,
                    &shelf_item,
                    &stack_item,
                    &capture_item,
                    &toggle_capture_item,
                    &toggle_auto_sync_item,
                    &sep2,
                    &send_item,
                    &circle_item,
                    &updates_item,
                    &settings_item,
                    &sep3,
                    &quit_item,
                ],
            )?;
            for (index, notice) in lock_unpoisoned(&app_state.startup_notices).iter().enumerate() {
                let message = MenuItem::with_id(
                    app, format!("startup-notice-{index}"), notice, false, None::<&str>,
                )?;
                menu.append(&message)?;
            }

            *lock_unpoisoned(&app_state.tray_handles) = Some(TrayHandles {
                status_item,
                capture_item: toggle_capture_item,
                auto_sync_item: toggle_auto_sync_item,
            });

            let tray = TrayIconBuilder::with_id(TRAY_ID)
                .show_menu_on_left_click(tray_opens_menu_on_left_click());
            let tray = if cfg!(target_os = "macos") {
                tray.icon_templated(tauri::image::Image::from_bytes(include_bytes!(
                    "../icons/tray.png"
                ))?)
            } else {
                tray.icon(app.default_window_icon().cloned().ok_or("Missing tray icon")?)
            };
            let _tray = tray
                .tooltip("UniSync")
                .menu(&menu)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "show" => show_standard_window(app, false, None),
                    "quick_shelf" => handle_hotkey_action(app, hotkeys::HotkeyAction::QuickShelf),
                    "copied_stack" => {
                        handle_hotkey_action(app, hotkeys::HotkeyAction::CopiedStack);
                    }
                    "send" | "circle" | "settings" => {
                        show_standard_window(app, false, Some(event.id.as_ref()));
                    }
                    "toggle_capture" => {
                        let app_handle = app.clone();
                        let state = app.state::<Arc<AppState>>().inner().clone();
                        let (setup_completed, next_enabled) = {
                            let p = read_unpoisoned(&state.prefs);
                            (p.setup_completed, !p.capture_enabled)
                        };
                        if !setup_completed {
                            show_standard_window(app, false, None);
                            tauri::async_runtime::spawn(async move {
                                refresh_tray(&app_handle, &state).await;
                            });
                        } else {
                            tauri::async_runtime::spawn(async move {
                                if let Err(error) =
                                    apply_capture_enabled(&app_handle, &state, next_enabled).await
                                {
                                    warn!("failed toggling automatic capture: {error}");
                                    refresh_tray(&app_handle, &state).await;
                                }
                            });
                        }
                    }
                    "toggle_auto_sync" => {
                        let app_handle = app.clone();
                        let state = app.state::<Arc<AppState>>().inner().clone();
                        let next_enabled = !read_unpoisoned(&state.prefs).automatic_clipboard_sync;
                        tauri::async_runtime::spawn(async move {
                            if let Err(error) =
                                apply_automatic_clipboard_sync(&app_handle, &state, next_enabled)
                                    .await
                            {
                                warn!("failed toggling automatic clipboard sync: {error}");
                                refresh_tray(&app_handle, &state).await;
                            }
                        });
                    }
                    "updates" => {
                        #[cfg(target_os = "macos")]
                        if is_native_sparkle_available() {
                            let _ = check_native_sparkle_updates();
                            return;
                        }
                        show_standard_window(app, false, Some("settings"));
                        let _ = app.emit("unisync://open-updates", ());
                    }
                    "capture" => {
                        let state = app.state::<Arc<AppState>>().inner().clone();
                        tauri::async_runtime::spawn(async move {
                            if let Err(error) = capture_clipboard(&state).await {
                                warn!("{error}");
                            }
                        });
                    }
                    "quit" => {
                        request_desktop_exit(app);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if !tray_opens_menu_on_left_click() {
                        if let TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        } = event
                        {
                            toggle_main_window(tray.app_handle());
                        }
                    }
                })
                .build(app)?;

            // Register opt-in personal remote host control delegate (PRO-86) using strictly
            // non-engine handles; tray refreshes are coalesced asynchronously via the shared
            // `tray_refresh_notify` task so both remote toggles and event-pump bursts refresh
            // label/tooltip/badge/checkmarks without blocking on the main thread.
            {
                let notify_rx = Arc::clone(&tray_refresh_notify);
                let tray_handle = handle.clone();
                let weak_state = Arc::downgrade(&app_state);
                let tray_refresh_task = tauri::async_runtime::spawn(async move {
                    loop {
                        notify_rx.notified().await;
                        let Some(st) = weak_state.upgrade() else {
                            break;
                        };
                        if st.shutting_down.load(Ordering::Acquire) {
                            break;
                        }
                        refresh_tray(&tray_handle, &st).await;
                    }
                });
                lock_unpoisoned(&app_state.background_tasks).push(tray_refresh_task);

                let backend = remote_host::TauriRemoteHostBackend::new(
                    handle.clone(),
                    &app_state.data_dir,
                    Arc::clone(&app_state.mcp_running),
                    Arc::clone(&app_state.shutting_down),
                    Arc::clone(&tray_refresh_notify),
                );
                let adapter = remote_host::DesktopRemoteHostAdapter::new(
                    Arc::clone(&app_state.prefs),
                    Arc::clone(&app_state.prefs_writer),
                    app_state.data_dir.clone(),
                    Arc::clone(&app_state.hotkey_registered),
                    Arc::clone(&app_state.effective_os),
                    Arc::clone(&app_state.auto_sync),
                    Arc::clone(&app_state.shutting_down),
                    backend,
                );
                engine.set_remote_host_delegate(Some(Arc::new(adapter)));
            }

            // Populate initial live tray status & tooltip
            {
                let tray_handle = handle.clone();
                let tray_state = app_state.clone();
                tauri::async_runtime::spawn(async move {
                    refresh_tray(&tray_handle, &tray_state).await;
                });
            }

            // Apply theme across all 4 canonical window labels and pre-warm `quick-overlay` (`CD-12`).
            apply_theme(&handle, prefs.appearance.theme);
            if let Err(err) = overlay_windows::prewarm_quick_overlay(&handle, &app_state.overlays) {
                warn!("failed pre-warming quick-overlay webview: {err}");
            }

            // Show centered Standard App Window on interactive launch unless `--minimized` or a
            // direct Wayland/CLI overlay action was passed.
            // Because `tauri.conf.json` keeps `"visible": false`, `--minimized` starts completely
            // silently in the tray with zero window flash.
            let start_minimized = std::env::args().any(|a| a == "--minimized");
            if let Some(action) = cli_overlay_action {
                dispatch_owner_ipc_action(&handle, action);
            } else if !start_minimized {
                show_standard_window(&handle, true, None);
            }

            info!("UniSync Desktop ready (Aether v5.1 Lean 4-Label Topology + Team Circles + Spaces)");
            Ok(())
        }
    };

    let setup_log_dir = log_dir.clone();
    let desktop = tauri::Builder::default()
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .setup(move |app| {
            if let Err(error) = setup(app) {
                if let Some(state) = app.try_state::<Arc<AppState>>() {
                    state.shutting_down.store(true, Ordering::Release);
                }
                startup::fail(&setup_log_dir, &error.to_string());
            }
            Ok(())
        })
        .on_window_event(|window, event| match event {
            WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. })
                if window.label() == overlay_windows::MAIN_WINDOW_LABEL =>
            {
                register_dropped_local_selections(window.app_handle(), paths);
            }
            WindowEvent::CloseRequested { api, .. } => {
                let shutting_down = window
                    .app_handle()
                    .try_state::<Arc<AppState>>()
                    .is_some_and(|s| s.shutting_down.load(Ordering::Acquire));
                if event_pump::should_prevent_window_close(window.label(), shutting_down) {
                    api.prevent_close();
                    let app = window.app_handle();
                    if overlay_windows::QUICK_OVERLAY_LABELS.contains(&window.label()) {
                        if let Some(state) = app.try_state::<Arc<AppState>>() {
                            overlay_windows::hide_quick_overlay(app, &state.overlays);
                        }
                    } else {
                        let _ = window.hide();
                    }
                }
            }
            WindowEvent::Focused(true)
                if event_pump::should_consume_pending_ui_refresh_on_focus(window.label()) =>
            {
                let app = window.app_handle();
                if let Some(state) = app.try_state::<Arc<AppState>>() {
                    if state.pending_ui_refresh.swap(false, Ordering::AcqRel) {
                        let _ = app.emit("unisync://changed", ());
                    }
                }
            }
            WindowEvent::Focused(false) => {
                remember_external_paste_target(window.app_handle());
            }
            _ => {}
        })
        .on_webview_event(|webview, event| {
            if let tauri::WebviewEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) = event {
                if webview.label() == overlay_windows::MAIN_WINDOW_LABEL {
                    register_dropped_local_selections(webview.app_handle(), paths);
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_status,
            reveal_mcp_token,
            reveal_desktop_log,
            take_startup_notices,
            get_appearance,
            set_appearance,
            get_clipboard_download_policy,
            set_clipboard_download_policy,
            keep_clipboard_item_offline,
            set_remote_arrivals,
            capture_now,
            history_summary,
            search_items,
            search_items_page,
            list_items,
            get_item,
            sync_clip_to_peer,
            clip_send::send_clips_to_peer,
            get_image,
            file_image_page,
            file_item_action,
            open_link,
            open_action_url,
            list_active_otps,
            capture_otp,
            copy_otp_item,
            consume_otp,
            dismiss_otp,
            paste_otp_item,
            get_otp_config,
            validate_otp_regex,
            set_otp_config,
            test_imap_otp,
            configure_imap_otp,
            get_otp_capture_status,
            request_notification_access,
            register_browser_native_host,
            hide_otp_pill,
            paste_item,
            copy_value,
            copy_image_bytes,
            paste_sequential,
            capture_dropped_files,
            stage_team_files,
            delete_item,
            restore_item,
            set_pinned,
            set_tags,
            edit_text,
            run_ocr,
            run_ocr_image_bytes,
            start_pairing_acceptor,
            cancel_pairing_acceptor,
            reset_pairing_lockout,
            pair_with_pin,
            pair_with_qr_uri,
            pairing_join_details,
            get_discovered_peers,
            request_nearby_pairing,
            respond_to_nearby_pairing,
            revoke_device,
            complete_setup,
            set_device_name,
            set_capture_enabled,
            set_automatic_clipboard_sync,
            set_hotkey,
            set_local_only_delete,
            set_url_previews_enabled,
            set_incoming_sync_toasts,
            set_retention_policy,
            set_excluded_apps,
            set_wayland_capture_unknown_source,
            set_autostart,
            configure_relay,
            export_backup,
            import_backup,
            hide_picker,
            list_transfers,
            send_files,
            accept_transfer,
            decline_transfer,
            cancel_transfer,
            clear_finished_transfers,
            set_transfer_prefs,
            reveal_path,
            open_path,
            check_for_updates,
            download_and_install_update,
            set_update_prefs,
            list_plugins,
            approve_plugin,
            revoke_plugin,
            run_plugin_on_item,
            set_mcp_enabled,
            open_standard,
            // Aether v5.1 — Quick Shelf Device Tabs (3)
            v5_commands::shelf::get_shelf_tab_state,
            v5_commands::shelf::search_device_hit_counts,
            v5_commands::shelf::set_device_tab_pref,
            // Aether v5.1 — LAN Team Circles, Selective Dispatch, Inbox & Shield (15)
            v5_commands::team::open_team_dispatch_with_items,
            v5_commands::team::list_team_circles,
            v5_commands::team::create_team_circle,
            v5_commands::team::join_team_circle_code,
            v5_commands::team::ask_to_join_team,
            v5_commands::team::team_activity,
            v5_commands::team::request_team_nearby_join,
            v5_commands::team::respond_team_nearby_join,
            v5_commands::team::revoke_team_member,
            v5_commands::team::leave_team_circle,
            v5_commands::team::dispatch_team_batch,
            v5_commands::team::cancel_team_dispatch,
            v5_commands::team::list_team_inbox,
            v5_commands::team::respond_team_offer,
            v5_commands::team::promote_team_item,
            v5_commands::team::dismiss_team_inbox_item,
            v5_commands::team::screen_items_shield,
            // Aether v5.1 — UniSync Spaces (7)
            v5_commands::spaces::get_spaces_state,
            v5_commands::spaces::set_spaces_enabled,
            v5_commands::spaces::set_clip_space,
            v5_commands::spaces::bridge_clip_once,
            v5_commands::spaces::set_work_safe,
            v5_commands::spaces::set_device_space_role,
            v5_commands::spaces::upsert_space_routing_rule,
            v5_commands::spaces::delete_space_routing_rule,
            // Aether v5.1 — Sequential Paste Stack (9)
            v5_commands::stack::get_paste_stack_state,
            v5_commands::stack::copy_paste_stack_joined,
            get_ambient_hud_state,
            v5_commands::stack::arm_paste_stack,
            v5_commands::stack::enqueue_paste_stack,
            v5_commands::stack::dequeue_paste_stack,
            v5_commands::stack::set_paste_stack_mode,
            v5_commands::stack::load_paste_stack,
            v5_commands::stack::paste_stack_next,
            v5_commands::stack::clear_paste_stack,
            v5_commands::stack::undo_paste_stack_pop,
            // Window orchestration, content visibility, hotkeys and drag staging
            v5_commands::overlay::get_content_hidden,
            v5_commands::overlay::set_content_hidden,
            v5_commands::overlay::open_quick_overlay,
            v5_commands::overlay::pending_work_overlay,
            v5_commands::overlay::acknowledge_work_overlay,
            v5_commands::overlay::hide_quick_overlay,
            v5_commands::overlay::resize_ambient_hud,
            v5_commands::overlay::check_paste_permission,
            v5_commands::overlay::request_paste_permission,
            v5_commands::overlay::resize_quick_overlay_stack,
            v5_commands::overlay::switch_quick_overlay_mode,
            v5_commands::overlay::open_shelf_popover,
            v5_commands::overlay::hide_shelf_popover,
            v5_commands::overlay::focus_main_item,
            v5_commands::overlay::get_hotkey_prefs,
            v5_commands::overlay::set_hotkey_prefs,
            v5_commands::overlay::stage_items_for_drag,
            // PRO-86 — Opt-In Remote Computer Controls (3)
            v5_commands::remote_control::list_remote_control_grants,
            v5_commands::remote_control::set_remote_control_grant,
            v5_commands::remote_control::revoke_remote_control_grant,
        ])
        .build(tauri::generate_context!())
        .unwrap_or_else(|error| startup::fail(&log_dir, &error.to_string()));
    desktop.run(|app, event| match event {
        tauri::RunEvent::ExitRequested { api, code, .. } => {
            let shutting_down = app
                .try_state::<Arc<AppState>>()
                .is_some_and(|s| s.shutting_down.load(Ordering::Acquire));
            if event_pump::should_prevent_exit_request(code, shutting_down) {
                api.prevent_exit();
            }
        }
        tauri::RunEvent::Exit => {
            shutdown_app_services(app);
        }
        #[cfg(target_os = "macos")]
        tauri::RunEvent::Reopen {
            has_visible_windows,
            ..
        } => {
            let (main_visible, main_minimized) = app
                .get_webview_window(overlay_windows::MAIN_WINDOW_LABEL)
                .map(|w| {
                    (
                        w.is_visible().unwrap_or(false),
                        w.is_minimized().unwrap_or(false),
                    )
                })
                .unwrap_or((false, false));
            if event_pump::should_show_main_on_macos_reopen(
                has_visible_windows,
                main_visible,
                main_minimized,
            ) {
                show_standard_window(app, false, None);
            }
        }
        _ => {}
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use unisync_core::ClipboardDownloadMode;

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_clipboard_write_timeout_starts_at_queueing() {
        let (queued_tx, queued_rx) = tokio::sync::oneshot::channel();
        let (completion_tx, completion_rx) = tokio::sync::oneshot::channel();
        let write = await_windows_clipboard_write(completion_rx, Some(queued_rx));
        tokio::pin!(write);
        assert!(tokio::time::timeout(Duration::ZERO, &mut write)
            .await
            .is_err());
        assert!(!completion_tx.is_closed());

        let queued_at = tokio::time::Instant::now() - Duration::from_secs(3);
        queued_tx.send(queued_at).unwrap();
        let error = tokio::time::timeout(Duration::from_secs(1), write)
            .await
            .expect("the queue timestamp should count toward the write timeout")
            .unwrap_err();
        assert!(error.contains("The clipboard did not respond"));
        assert!(completion_tx.is_closed());
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_clipboard_write_reports_preparation_failure_without_queueing() {
        let (queued_tx, queued_rx) = tokio::sync::oneshot::channel();
        let (completion_tx, completion_rx) = tokio::sync::oneshot::channel();
        completion_tx
            .send(Err(PlatformError::Other("Attachment unavailable".into())))
            .unwrap();
        drop(queued_tx);

        let error = tokio::time::timeout(
            Duration::from_secs(1),
            await_windows_clipboard_write(completion_rx, Some(queued_rx)),
        )
        .await
        .expect("a preparation failure should end the wait without a queue signal")
        .unwrap_err();
        assert!(error.contains("Attachment unavailable"));
    }

    #[tokio::test]
    async fn plugin_input_hydrates_large_text_and_html_in_full() {
        let (_dir, engine) = test_engine("plugin text test", PlatformKind::Windows).await;
        let text = format!("{}\nend of clip", "clipboard data\n".repeat(6000));
        let html = format!("<article>{text}</article>");
        let record = engine
            .capture_manual_text(
                text.clone(),
                Some(html.clone()),
                None,
                &ClipboardProbe::default(),
            )
            .await
            .unwrap()
            .unwrap();
        assert!(record
            .representations
            .iter()
            .any(|rep| rep.blob_ref.is_some()));
        let input = build_plugin_input(&engine, record).await.unwrap();
        assert_eq!(input.text.as_deref(), Some(text.as_str()));
        assert_eq!(input.html.as_deref(), Some(html.as_str()));
    }

    #[tokio::test]
    async fn plugin_saves_oversized_replacement_separately_and_rejects_a_stale_edit() {
        let (_dir, engine) = test_engine("plugin output test", PlatformKind::Windows).await;
        let record = engine
            .capture_manual_text("Original".into(), None, None, &ClipboardProbe::default())
            .await
            .unwrap()
            .unwrap();
        let text = "full plugin result\n".repeat(5000);
        let notice = apply_plugin_text_replacement(
            &engine, record.id, record.updated_hlc, "test", text.clone(), None,
        )
        .await
        .unwrap();
        assert!(notice.contains("new clipboard item"));
        let source = load_paste_candidate(&engine, record.id).unwrap().unwrap();
        assert_eq!(source.plain_text_preview().as_deref(), Some("Original"));
        let page = engine.search_page(&ShelfSearchFilter { limit: 10, ..Default::default() }, None, false).unwrap();
        let output = page.items.into_iter().find(|item| item.id != record.id).unwrap();
        assert_eq!(build_plugin_input(&engine, output).await.unwrap().text, Some(text));

        assert!(engine.edit_text(record.id, "Newer".into(), None).await.unwrap());
        let result = apply_plugin_text_replacement(
            &engine, record.id, record.updated_hlc, "test", "Stale".into(), None,
        )
        .await;
        assert!(result.unwrap_err().contains("changed while the plugin was running"));
        let current = load_paste_candidate(&engine, record.id).unwrap().unwrap();
        assert_eq!(current.plain_text_preview().as_deref(), Some("Newer"));
    }

    #[test]
    fn damaged_settings_preserve_original_and_pause_recovered_preferences() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("desktop_prefs.json");
        let saved = DesktopPrefs {
            wayland_capture_unknown_source: true,
            excluded_apps: vec!["Private editor".into()],
            ..DesktopPrefs::default()
        };
        write_desktop_prefs_to_dir(root.path(), &saved).unwrap();
        write_desktop_prefs_to_dir(root.path(), &DesktopPrefs::default()).unwrap();
        let damaged = b"{\"excluded_apps\":[\"Private editor\"]";
        std::fs::write(&path, damaged).unwrap();

        let (prefs, original) = load_desktop_prefs(root.path()).unwrap();
        assert_eq!(prefs.excluded_apps, saved.excluded_apps);
        assert!(!prefs.capture_enabled);
        assert!(!prefs.automatic_clipboard_sync);
        assert!(!prefs.wayland_capture_unknown_source);
        let original = original.unwrap();
        assert!(original.new_backup);
        assert_eq!(std::fs::read(&original.backup_path).unwrap(), damaged);
        assert_eq!(std::fs::read(path).unwrap(), damaged);
        let (_, second) = load_desktop_prefs(root.path()).unwrap();
        let second = second.unwrap();
        assert!(!second.new_backup);
        assert_eq!(second.backup_path, original.backup_path);
    }

    #[test]
    fn backed_up_settings_never_copy_a_migrated_relay_token_as_plaintext() {
        let root = tempfile::tempdir().unwrap();
        let mut legacy = DesktopPrefs {
            relay_token: Some("synthetic-relay-secret".into()),
            ..DesktopPrefs::default()
        };
        write_desktop_prefs_to_dir(root.path(), &legacy).unwrap();
        let id = Uuid::now_v7();
        legacy.relay_credential = Some(id);
        write_desktop_prefs_to_dir(root.path(), &legacy).unwrap();

        for name in ["desktop_prefs.json", "desktop_prefs.json.bak"] {
            let raw = std::fs::read_to_string(root.path().join(name)).unwrap();
            assert!(!raw.contains("synthetic-relay-secret"));
            let disk: DesktopPrefs = serde_json::from_str(&raw).unwrap();
            assert_eq!(disk.relay_credential, Some(id));
            assert!(disk.relay_token.is_none());
        }
    }

    #[test]
    fn toggle_only_hides_when_visible_unminimized_and_focused() {
        assert!(should_hide_on_toggle(true, false, true));
        assert!(!should_hide_on_toggle(true, false, false));
        assert!(!should_hide_on_toggle(true, true, true));
        assert!(!should_hide_on_toggle(false, false, false));
    }

    #[test]
    fn linux_tray_title_tracks_capture_and_sync_without_showing_peer_details() {
        assert_eq!(linux_tray_title(false, false, false), None);
        assert_eq!(linux_tray_title(true, true, false), Some("Manual"));
        assert_eq!(linux_tray_title(true, false, false), Some("Paused · Manual"));
        assert_eq!(linux_tray_title(true, false, true), Some("Paused"));
        assert_eq!(linux_tray_title(true, true, true), None);
    }

    #[test]
    fn tray_status_label_reflects_setup_pause_sync_and_peers() {
        let (setup_lbl, _) = format_tray_status_label(false, true, true, 0);
        assert!(setup_lbl.contains("Finish setup"));

        let (paused_lbl, _) = format_tray_status_label(true, false, true, 2);
        assert!(paused_lbl.contains("Capture paused"));
        assert!(paused_lbl.contains("2 peers"));

        let (manual_lbl, _) = format_tray_status_label(true, true, false, 1);
        assert!(manual_lbl.contains("Manual sync"));
        assert!(manual_lbl.contains("1 peer"));

        let (online_lbl, _) = format_tray_status_label(true, true, true, 3);
        assert!(online_lbl.contains("3 peers online"));
    }

    #[test]
    fn relay_token_update_preserves_existing_unless_replaced_or_cleared() {
        let saved = Some("secret-token".to_string());
        // Blank / omitted preserves existing token
        assert_eq!(
            resolve_relay_token_update(saved.clone(), None, None),
            saved
        );
        assert_eq!(
            resolve_relay_token_update(saved.clone(), None, Some(false)),
            saved
        );
        // Explicit empty string or clear_token=true clears saved token
        assert_eq!(
            resolve_relay_token_update(saved.clone(), Some("".into()), None),
            None
        );
        assert_eq!(
            resolve_relay_token_update(saved.clone(), None, Some(true)),
            None
        );
        // Non-empty replacement updates token cleanly
        assert_eq!(
            resolve_relay_token_update(saved, Some("  new-token  ".into()), None),
            Some("new-token".to_string())
        );
    }

    #[cfg(windows)]
    #[test]
    fn strip_windows_verbatim_prefix_handles_standard_and_unc_paths() {
        assert_eq!(
            strip_windows_verbatim_prefix(Path::new(r"\\?\C:\Users\demo\report, v2.pdf")),
            PathBuf::from(r"C:\Users\demo\report, v2.pdf")
        );
        assert_eq!(
            strip_windows_verbatim_prefix(Path::new(r"\\?\UNC\server\share\file.txt")),
            PathBuf::from(r"\\?\UNC\server\share\file.txt")
        );
    }

    #[test]
    fn automatic_clipboard_sync_defaults_on_and_persists_independently() {
        let mut prefs: DesktopPrefs = serde_json::from_value(serde_json::json!({
            "setup_completed": true,
            "capture_enabled": false,
            "remote_arrivals": false,
            "excluded_apps": ["Private app"]
        }))
        .expect("read older desktop preferences");
        assert!(prefs.automatic_clipboard_sync);
        assert!(!prefs.url_previews_enabled);
        assert!(!DesktopPrefs::default().url_previews_enabled);
        prefs.automatic_clipboard_sync = false;

        let stored = serde_json::to_vec(&prefs).expect("save desktop preferences");
        let reopened: DesktopPrefs =
            serde_json::from_slice(&stored).expect("reopen desktop preferences");
        assert!(!reopened.automatic_clipboard_sync);
        assert!(!reopened.capture_enabled);
        assert!(!reopened.remote_arrivals);
        assert!(reopened.setup_completed);
        assert_eq!(reopened.excluded_apps, ["Private app"]);
    }

    pub(super) async fn test_engine(
        name: &str,
        platform: PlatformKind,
    ) -> (tempfile::TempDir, Arc<UniSyncEngine>) {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut cfg = EngineConfig::default_for(dir.path().to_path_buf(), name.into(), platform);
        cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;
        cfg.url_previews_enabled = false;
        let engine = UniSyncEngine::start(cfg).await.expect("start test engine");
        (dir, engine)
    }

    #[tokio::test]
    async fn desktop_policy_state_json_and_offline_helpers_match_core_contract() {
        let (_dir, engine) = test_engine("Desktop-QA", PlatformKind::Windows).await;

        let initial = engine.clipboard_download_policy();
        assert_eq!(initial.effective.mode, ClipboardDownloadMode::SizeLimit);
        assert_eq!(initial.effective.limit_bytes, 100 * 1024 * 1024);
        assert!(!initial.uses_shared);
        assert!(initial.shared.is_none());

        let json = serde_json::to_value(&initial).expect("serialize policy state");
        assert_eq!(json["effective"]["mode"], "size_limit");
        assert_eq!(json["effective"]["limit_bytes"], 100 * 1024 * 1024);
        assert_eq!(json["uses_shared"], false);
        assert!(json["shared"].is_null());

        // Invalid non-size mode with non-zero bytes is rejected.
        assert!(engine
            .set_clipboard_download_policy(
                ClipboardDownloadPolicy {
                    mode: ClipboardDownloadMode::Off,
                    limit_bytes: 1024,
                },
                false,
            )
            .is_err());

        // Apply to circle sets shared rule and becomes effective.
        let shared = engine
            .set_clipboard_download_policy(
                ClipboardDownloadPolicy {
                    mode: ClipboardDownloadMode::TextOnly,
                    limit_bytes: 0,
                },
                true,
            )
            .expect("apply shared rule");
        assert!(shared.uses_shared);
        assert_eq!(shared.effective.mode, ClipboardDownloadMode::TextOnly);
        assert_eq!(shared.shared, Some(shared.effective));

        // Local override takes precedence over current shared rule without clearing shared.
        let overridden = engine
            .set_clipboard_download_policy(
                ClipboardDownloadPolicy {
                    mode: ClipboardDownloadMode::SizeLimit,
                    limit_bytes: 25 * 1024 * 1024,
                },
                false,
            )
            .expect("apply local override");
        assert!(!overridden.uses_shared);
        assert_eq!(overridden.local.limit_bytes, 25 * 1024 * 1024);
        assert_eq!(overridden.effective.limit_bytes, 25 * 1024 * 1024);
        assert_eq!(
            overridden.shared.map(|p| p.mode),
            Some(ClipboardDownloadMode::TextOnly)
        );

        engine.shutdown();
    }

    #[tokio::test]
    async fn cached_image_reads_only_verified_local_blobs_and_refs_without_network_pull() {
        let (_dir, engine) = test_engine("Desktop-Image-Cache-QA", PlatformKind::Windows).await;

        let ref_dir = tempfile::tempdir().expect("ref dir");
        let ref_path = ref_dir.path().join("local-ref.png");
        let ref_bytes = include_bytes!("../icons/32x32.png").to_vec();
        std::fs::write(&ref_path, &ref_bytes).expect("write ref file");
        let probe = ClipboardProbe {
            source_app_name: Some("QA".into()),
            ..Default::default()
        };
        let captured = engine
            .capture_local_image(
                ref_bytes.clone(),
                "image/png".into(),
                Some(32),
                Some(32),
                None,
                &probe,
            )
            .await
            .expect("capture image")
            .expect("captured image record");
        let ref_blob = captured
            .representations
            .iter()
            .find(|r| r.rep_type == PasteType::Image)
            .and_then(|r| r.blob_ref.clone())
            .expect("image blob ref");
        let preview = |record| image_preview::load(&engine, record, image_preview::Preview::Cached, None, || panic!("network pull"));
        let cached = preview(captured.clone()).await.unwrap();
        assert!(cached.starts_with("data:image/png;base64,"));
        assert!(engine
            .read_local_blob(ref_blob.blob_hash, 4)
            .unwrap()
            .is_none());
        let mut oversized = captured.clone();
        oversized.representations[0]
            .blob_ref
            .as_mut()
            .unwrap()
            .total_size_bytes = u64::MAX;
        assert!(preview(oversized).await.unwrap_err().contains("limit"));

        // Remove the cache copy so the preview must resolve via a verified local reference.
        engine
            .blob_store()
            .delete_blob(&ref_blob.blob_hash)
            .expect("delete blob cache copy");
        assert!(preview(captured.clone()).await.is_err());
        engine
            .storage()
            .remember_components(captured.id, &[(ref_blob.blob_hash, ref_path.clone())])
            .expect("remember ref");
        assert_eq!(preview(captured.clone()).await.unwrap(), cached);
        let mut changed = ref_bytes.clone();
        changed[0] ^= 1;
        std::fs::write(&ref_path, changed).unwrap();
        assert!(engine
            .read_local_blob(ref_blob.blob_hash, ref_blob.total_size_bytes)
            .unwrap()
            .is_none());
        std::fs::write(&ref_path, ref_bytes).unwrap();
        assert!(!engine.clipboard_item_kept_offline(captured.id));
        engine
            .keep_clipboard_item_offline(captured.id)
            .await
            .expect("keep offline");
        assert!(engine.clipboard_item_kept_offline(captured.id));

        engine.shutdown();
    }

    #[tokio::test]
    async fn smart_lenses_otp_capture_and_entities_work_through_desktop_engine() {
        let (_dir, engine) = test_engine("Desktop-OTP-QA", PlatformKind::Windows).await;

        let otp_rec = engine
            .capture_otp(OtpCaptureInput {
                raw_text: "Your GitHub verification code is 482910. Valid for 5 minutes.".into(),
                title: Some("GitHub".into()),
                sender: Some("GitHub".into()),
                app_id: Some("com.apple.MobileSMS".into()),
                app_name: Some("Messages".into()),
                channel: unisync_protocol::OtpChannel::Sms,
                received_at_ms: 0,
            })
            .await
            .expect("capture otp")
            .expect("otp saved");
        assert_eq!(classify_smart_lens(&otp_rec), SmartLens::Codes);
        assert_eq!(history_code_count(&engine, None, None).unwrap().active_otps, 1);
        assert_eq!(history_code_count(&engine, None, Some("work".into())).unwrap().active_otps, 0);
        assert_eq!(history_code_count(&engine, Some("ab".repeat(16)), None).unwrap().active_otps, 0);
        assert!(otp_rec.otp_info.is_some());
        assert!(otp_rec.expires_at_ms.is_some());
        let otp_entities = detect_entities(&otp_rec);
        assert!(otp_entities
            .iter()
            .any(|e| e.kind == unisync_protocol::DetectedEntityKind::Otp));

        let contact_rec = engine
            .capture_local_text(
                "Contact support@unisync.org or call +1 (415) 555-0199".into(),
                None,
                None,
                &ClipboardProbe::default(),
            )
            .await
            .expect("capture contact")
            .expect("contact saved");
        assert_eq!(classify_smart_lens(&contact_rec), SmartLens::WebContacts);
        let contact_entities = detect_entities(&contact_rec);
        assert!(contact_entities
            .iter()
            .any(|e| e.kind == unisync_protocol::DetectedEntityKind::Email));

        let counts = engine.smart_lens_counts().expect("smart lens counts");
        assert_eq!(counts.get(&SmartLens::Codes).copied(), Some(1));
        assert_eq!(counts.get(&SmartLens::WebContacts).copied(), Some(1));

        let active = engine.list_active_otps().expect("active otps");
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].id, otp_rec.id);

        assert!(engine.consume_otp(otp_rec.id, true).await.expect("burn otp"));
        assert!(engine.list_active_otps().expect("after burn").is_empty());
        assert_eq!(history_code_count(&engine, None, None).unwrap().active_otps, 0);

        engine.shutdown();
    }

    #[test]
    fn desktop_prefs_migrates_legacy_hotkey_and_parses_cli_wayland_overlay_actions() {
        let legacy: DesktopPrefs = serde_json::from_value(serde_json::json!({
            "hotkey": "Ctrl+Shift+H",
            "setup_completed": true
        }))
        .expect("deserialize v0.7.1 DesktopPrefs without hotkeys field");
        assert!(legacy.hotkeys.is_none());
        let migrated = legacy.effective_hotkeys();
        assert_eq!(migrated.quick_shelf, "Ctrl+Shift+H");
        assert!(hotkeys::validate_hotkey_prefs(&migrated).is_ok());

        assert_eq!(
            parse_cli_overlay_action_from_args(["unisync-desktop", "--overlay", "stack"]),
            Some(overlay_windows::OwnerIpcOverlayAction::OpenCopiedStack)
        );
        assert_eq!(
            parse_cli_overlay_action_from_args(["unisync-desktop", "--overlay=shelf"]),
            Some(overlay_windows::OwnerIpcOverlayAction::OpenQuickShelf)
        );
        assert_eq!(
            parse_cli_overlay_action_from_args(["unisync-desktop", "--paste-next"]),
            Some(overlay_windows::OwnerIpcOverlayAction::PasteStackNext)
        );
        assert_eq!(
            parse_cli_overlay_action_from_args(["unisync-desktop", "--minimized"]),
            None
        );
        assert_eq!(tray_opens_menu_on_left_click(), cfg!(target_os = "macos"));
    }

    #[tokio::test]
    async fn overlay_trigger_listener_authenticates_and_dispatches_wayland_actions() {
        let dir = tempfile::tempdir().expect("tempdir");
        let received = Arc::new(Mutex::new(Vec::new()));
        let recv_cb = Arc::clone(&received);

        let mut listener = OverlayTriggerListener::start(dir.path(), move |action| {
            lock_unpoisoned(&recv_cb).push(action);
        })
        .await
        .expect("start overlay trigger listener");

        let dir_path = dir.path().to_path_buf();
        let ok_stack = tokio::task::spawn_blocking(move || {
            try_send_overlay_ipc_action(
                &dir_path,
                &overlay_windows::OwnerIpcOverlayAction::OpenCopiedStack,
            )
        })
        .await
        .unwrap();
        assert!(ok_stack);

        let dir_path2 = dir.path().to_path_buf();
        let ok_next = tokio::task::spawn_blocking(move || {
            try_send_overlay_ipc_action(
                &dir_path2,
                &overlay_windows::OwnerIpcOverlayAction::PasteStackNext,
            )
        })
        .await
        .unwrap();
        assert!(ok_next);

        let got = lock_unpoisoned(&received).clone();
        assert_eq!(
            got,
            vec![
                overlay_windows::OwnerIpcOverlayAction::OpenCopiedStack,
                overlay_windows::OwnerIpcOverlayAction::PasteStackNext,
            ]
        );

        listener.stop();
        assert!(!overlay_ipc_file_path(dir.path()).exists());
    }

    #[tokio::test]
    async fn v5_engine_spaces_shelf_and_team_dto_conversions_match_frontend_contract() {
        let (_dir, engine) = test_engine("Desktop-V5-QA", PlatformKind::Windows).await;

        let spaces = engine.set_spaces_enabled(true).expect("enable spaces");
        let spaces_dto = v5_commands::spaces::spaces_state_to_dto(spaces);
        assert!(spaces_dto.enabled);
        let spaces_json = serde_json::to_value(&spaces_dto).expect("serialize spaces dto");
        assert_eq!(spaces_json["enabled"], true);

        let circle = engine
            .create_team_circle(unisync_core::CreateTeamCircleParams {
                name: "Design Sprint".into(),
                monogram: Some("DS".into()),
                ..Default::default()
            })
            .expect("create team circle");
        let circle_dto = v5_commands::team::team_circle_view_to_dto(circle);
        let circle_json = serde_json::to_value(&circle_dto).expect("serialize team circle dto");
        assert_eq!(circle_json["name"], "Design Sprint");
        assert_eq!(circle_json["monogram"], "DS");
        assert_eq!(circle_json["ttl_mode"], "ephemeral_4h");
        assert_eq!(circle_json["local_role"], "host");
        assert_eq!(circle_json["status"], "active");

        let tab_state = engine
            .get_shelf_tab_state(None)
            .await
            .expect("get shelf tab state");
        let tab_dto = v5_commands::shelf::shelf_tab_state_to_dto(tab_state);
        assert_eq!(tab_dto.active_team_circles_count, 1);
        assert!(tab_dto.spaces_enabled);

        engine.shutdown();
    }

    #[test]
    fn desktop_prefs_appearance_round_trips_all_accents_themes_and_densities() {
        let all_accents = [
            (Accent::Indigo, "indigo"),
            (Accent::Teal, "teal"),
            (Accent::Sky, "sky"),
            (Accent::Violet, "violet"),
            (Accent::Emerald, "emerald"),
            (Accent::Amber, "amber"),
        ];
        let all_themes = [
            (Theme::System, "system"),
            (Theme::Dark, "dark"),
            (Theme::Light, "light"),
        ];
        let all_densities = [
            (Density::Comfortable, "comfortable"),
            (Density::Compact, "compact"),
        ];

        for (accent, accent_wire) in all_accents {
            for (theme, theme_wire) in all_themes {
                for (density, density_wire) in all_densities {
                    let prefs = DesktopPrefs {
                        setup_completed: true,
                        device_name: Some("Workstation".into()),
                        appearance: Appearance {
                            theme,
                            accent,
                            density,
                        },
                        ..DesktopPrefs::default()
                    };
                    let raw = serde_json::to_string_pretty(&prefs).expect("serialize DesktopPrefs");
                    let value: serde_json::Value =
                        serde_json::from_str(&raw).expect("parse serialized json");
                    assert_eq!(value["accent"], accent_wire);
                    assert_eq!(value["theme"], theme_wire);
                    assert_eq!(value["density"], density_wire);

                    let reopened = parse_desktop_prefs(&raw);
                    assert_eq!(
                        reopened.appearance,
                        Appearance {
                            theme,
                            accent,
                            density,
                        }
                    );
                    assert!(reopened.setup_completed);
                    assert_eq!(reopened.device_name.as_deref(), Some("Workstation"));
                }
            }
        }
    }

    #[test]
    fn desktop_prefs_appearance_falls_back_gracefully_without_wiping_sibling_prefs() {
        // Missing appearance keys fall back to defaults while preserving sibling prefs.
        let missing = parse_desktop_prefs(
            r#"{
                "setup_completed": true,
                "device_name": "Studio Mac",
                "excluded_apps": ["1Password"]
            }"#,
        );
        assert_eq!(missing.appearance, Appearance::default());
        assert!(missing.setup_completed);
        assert_eq!(missing.device_name.as_deref(), Some("Studio Mac"));
        assert_eq!(missing.excluded_apps, ["1Password"]);

        // Null, unknown string (including UI labels like "cobalt"), and wrong-type values fall back
        // per-field while preserving sibling appearance fields and all other DesktopPrefs.
        let invalid_cases = [
            serde_json::json!({
                "setup_completed": true,
                "device_name": "PrabeshPC",
                "excluded_apps": ["Bitwarden"],
                "theme": "light",
                "accent": null,
                "density": "compact"
            }),
            serde_json::json!({
                "setup_completed": true,
                "device_name": "PrabeshPC",
                "excluded_apps": ["Bitwarden"],
                "theme": "light",
                "accent": "cobalt",
                "density": "compact"
            }),
            serde_json::json!({
                "setup_completed": true,
                "device_name": "PrabeshPC",
                "excluded_apps": ["Bitwarden"],
                "theme": "light",
                "accent": 42,
                "density": "compact"
            }),
            serde_json::json!({
                "setup_completed": true,
                "device_name": "PrabeshPC",
                "excluded_apps": ["Bitwarden"],
                "theme": "light",
                "accent": { "name": "teal" },
                "density": "compact"
            }),
        ];
        for case in invalid_cases {
            let parsed = parse_desktop_prefs(&case.to_string());
            assert_eq!(parsed.appearance.accent, Accent::Indigo);
            assert_eq!(parsed.appearance.theme, Theme::Light);
            assert_eq!(parsed.appearance.density, Density::Compact);
            assert!(parsed.setup_completed);
            assert_eq!(parsed.device_name.as_deref(), Some("PrabeshPC"));
            assert_eq!(parsed.excluded_apps, ["Bitwarden"]);
        }

        // Invalid theme and density also fall back independently while preserving valid accent.
        let bad_theme_and_density = parse_desktop_prefs(
            r#"{
                "setup_completed": true,
                "device_name": "PraBookPro",
                "theme": "obsidian",
                "accent": "emerald",
                "density": 99
            }"#,
        );
        assert_eq!(
            bad_theme_and_density.appearance,
            Appearance {
                theme: Theme::System,
                accent: Accent::Emerald,
                density: Density::Comfortable,
            }
        );
        assert!(bad_theme_and_density.setup_completed);
        assert_eq!(
            bad_theme_and_density.device_name.as_deref(),
            Some("PraBookPro")
        );

        // Completely malformed JSON still falls back to DesktopPrefs::default() without panicking.
        assert_eq!(
            parse_desktop_prefs("{not valid json").appearance,
            Appearance::default()
        );
    }

    #[test]
    fn appearance_enums_reject_invalid_ipc_values_and_match_event_wire_name() {
        assert_eq!(
            overlay_windows::EVENT_APPEARANCE_CHANGED,
            "unisync://appearance-changed"
        );
        assert!(serde_json::from_str::<Accent>("\"cobalt\"").is_err());
        assert!(serde_json::from_str::<Accent>("\"Indigo\"").is_err());
        assert!(serde_json::from_str::<Accent>("null").is_err());
        assert!(serde_json::from_str::<Theme>("\"obsidian\"").is_err());
        assert!(serde_json::from_str::<Density>("\"spacious\"").is_err());
    }

    #[tokio::test]
    async fn search_items_page_helper_and_dto_contract_cover_paging_filters_and_errors() {
        let (_dir, engine) = test_engine("Desktop-Paging-QA", PlatformKind::Windows).await;

        let probe = ClipboardProbe::default();
        let text1 = engine
            .capture_manual_text("plain paragraph alpha".into(), None, None, &probe)
            .await
            .unwrap()
            .unwrap();
        tokio::time::sleep(Duration::from_millis(5)).await;
        let code1 = engine
            .capture_manual_text(
                "fn solve(x: usize) -> usize {\n    return x + 1;\n}".into(),
                None,
                None,
                &probe,
            )
            .await
            .unwrap()
            .unwrap();
        tokio::time::sleep(Duration::from_millis(5)).await;
        let email1 = engine
            .capture_manual_text("Contact ops@unisync.dev for help".into(), None, None, &probe)
            .await
            .unwrap()
            .unwrap();
        tokio::time::sleep(Duration::from_millis(5)).await;
        let email2 = engine
            .capture_manual_text("Contact dev@unisync.dev for docs".into(), None, None, &probe)
            .await
            .unwrap()
            .unwrap();
        tokio::time::sleep(Duration::from_millis(5)).await;
        let rich1 = engine
            .capture_manual_text(
                "styled heading".into(),
                Some("<h1>styled heading</h1>".into()),
                None,
                &probe,
            )
            .await
            .unwrap()
            .unwrap();

        // 1. Default page (limit None -> 60) + exact JSON DTO shape matching `types.ts`
        let full = execute_search_items_page(
            &engine, None, None, None, None, None, false, None, None, None, None, None, None,
        )
        .expect("full page");
        assert_eq!(full.items.len(), 5);
        assert!(!full.has_more);
        assert!(full.next_cursor.is_none());
        assert_eq!(full.total_count, Some(5));

        let json = serde_json::to_value(&full).expect("serialize HistoryPageDto");
        assert!(json["items"].is_array());
        assert!(json["next_cursor"].is_null());
        assert_eq!(json["has_more"], false);
        assert_eq!(json["total_count"], 5);

        // 2. Multi-page cursor paging with limit = 2 (SQL-native includes fresh total_count on all pages)
        let p0 = execute_search_items_page(
            &engine,
            None,
            None,
            None,
            None,
            None,
            false,
            None,
            None,
            None,
            Some(2),
            None,
            None,
        )
        .expect("page 0");
        assert_eq!(p0.items.len(), 2);
        assert!(p0.has_more);
        assert_eq!(p0.total_count, Some(5));
        let c0 = p0.next_cursor.clone().expect("cursor 0");

        let p1 = execute_search_items_page(
            &engine,
            None,
            None,
            None,
            None,
            None,
            false,
            None,
            None,
            None,
            Some(2),
            Some(c0.clone()),
            None,
        )
        .expect("page 1");
        assert_eq!(p1.items.len(), 2);
        assert!(p1.has_more);
        assert_eq!(p1.total_count, Some(5));
        let c1 = p1.next_cursor.clone().expect("cursor 1");

        let p2 = execute_search_items_page(
            &engine,
            None,
            None,
            None,
            None,
            None,
            false,
            None,
            None,
            None,
            Some(2),
            Some(c1),
            None,
        )
        .expect("page 2");
        assert_eq!(p2.items.len(), 1);
        assert!(!p2.has_more);
        assert!(p2.next_cursor.is_none());
        assert_eq!(p2.total_count, Some(5));

        let all_ids: Vec<String> = p0
            .items
            .iter()
            .chain(p1.items.iter())
            .chain(p2.items.iter())
            .map(|dto| dto.id.clone())
            .collect();
        assert_eq!(
            all_ids,
            vec![
                rich1.id.to_string(),
                email2.id.to_string(),
                email1.id.to_string(),
                code1.id.to_string(),
                text1.id.to_string(),
            ]
        );

        // 3. Limit clamping: limit = Some(0) clamps to 1
        let clamped = execute_search_items_page(
            &engine,
            None,
            None,
            None,
            None,
            None,
            false,
            None,
            None,
            None,
            Some(0),
            None,
            None,
        )
        .expect("clamped page");
        assert_eq!(clamped.items.len(), 1);
        assert!(clamped.has_more);

        // 4. SQL-native `kind` filters ("Code", "Rich", "Text")
        let code_page = execute_search_items_page(
            &engine,
            None,
            None,
            None,
            Some("Code".into()),
            None,
            false,
            None,
            None,
            None,
            Some(10),
            None,
            None,
        )
        .expect("code page");
        assert_eq!(code_page.total_count, Some(1));
        assert_eq!(code_page.items[0].id, code1.id.to_string());

        let rich_page = execute_search_items_page(
            &engine,
            None,
            None,
            None,
            Some("Rich".into()),
            None,
            false,
            None,
            None,
            None,
            Some(10),
            None,
            None,
        )
        .expect("rich page");
        assert_eq!(rich_page.total_count, Some(1));
        assert_eq!(rich_page.items[0].id, rich1.id.to_string());

        // 5. Regex SmartLens (`web_contacts`): include_total defaults to true on page 0, false on page 1
        let lens0 = execute_search_items_page(
            &engine,
            None,
            None,
            None,
            None,
            Some("web_contacts".into()),
            false,
            None,
            None,
            None,
            Some(1),
            None,
            None,
        )
        .expect("lens page 0");
        assert_eq!(lens0.total_count, Some(2));
        assert!(lens0.has_more);
        assert_eq!(lens0.items[0].id, email2.id.to_string());

        let lens1 = execute_search_items_page(
            &engine,
            None,
            None,
            None,
            None,
            Some("web_contacts".into()),
            false,
            None,
            None,
            None,
            Some(1),
            lens0.next_cursor.clone(),
            None,
        )
        .expect("lens page 1");
        assert_eq!(lens1.total_count, None);
        assert!(!lens1.has_more);
        assert_eq!(lens1.items[0].id, email1.id.to_string());

        // Explicit `include_total = Some(true)` overrides default on cursor page
        let lens1_with_total = execute_search_items_page(
            &engine,
            None,
            None,
            None,
            None,
            Some("web_contacts".into()),
            false,
            None,
            None,
            None,
            Some(1),
            lens0.next_cursor,
            Some(true),
        )
        .expect("lens page 1 explicit total");
        assert_eq!(lens1_with_total.total_count, Some(2));

        // 6. Malformed & sort_order-mismatched cursors return clean Err
        assert!(execute_search_items_page(
            &engine,
            None,
            None,
            None,
            None,
            None,
            false,
            None,
            None,
            None,
            Some(10),
            Some("not-a-valid-cursor".into()),
            None,
        )
        .is_err());

        assert!(execute_search_items_page(
            &engine,
            None,
            None,
            None,
            None,
            None,
            false,
            None,
            None,
            Some("chronological".into()),
            Some(10),
            Some(c0), // PinnedFirst cursor passed to ChronologicalOnly query!
            None,
        )
        .is_err());

        engine.shutdown();
    }

    #[test]
    fn h_privacy_concurrent_capture_and_exclusion_updates_never_apply_out_of_order() {
        use std::sync::Barrier;

        let dir = tempfile::tempdir().unwrap();
        let initial = DesktopPrefs {
            setup_completed: true,
            capture_enabled: true,
            excluded_apps: Vec::new(),
            ..DesktopPrefs::default()
        };
        write_desktop_prefs_to_dir(dir.path(), &initial).unwrap();

        let prefs = Arc::new(RwLock::new(initial));
        let prefs_writer = Arc::new(Mutex::new(()));
        let runtime_policy = Arc::new(Mutex::new(privacy_policy_from_prefs(
            &read_unpoisoned(&prefs),
        )));
        let applied_log = Arc::new(Mutex::new(Vec::<PrivacyPolicyConfig>::new()));

        // Part 1: Deterministic gate inside Thread 1's `apply_runtime` proves Thread 2 CANNOT
        // overtake Thread 1 and apply a newer runtime policy before Thread 1 finishes applying.
        let (t1_in_apply_tx, t1_in_apply_rx) = std::sync::mpsc::sync_channel::<()>(1);
        let (release_t1_tx, release_t1_rx) = std::sync::mpsc::channel::<()>();
        let (t2_started_tx, t2_started_rx) = std::sync::mpsc::sync_channel::<()>(1);
        let t2_applied = Arc::new(AtomicBool::new(false));

        let p1 = Arc::clone(&prefs);
        let w1 = Arc::clone(&prefs_writer);
        let d1 = dir.path().to_path_buf();
        let r1 = Arc::clone(&runtime_policy);
        let log1 = Arc::clone(&applied_log);
        let t1 = std::thread::spawn(move || {
            mutate_privacy_prefs_transactional(
                &p1,
                &w1,
                &d1,
                |prefs| {
                    prefs.excluded_apps = vec!["1Password".into()];
                },
                |policy| {
                    let _ = t1_in_apply_tx.send(());
                    release_t1_rx
                        .recv_timeout(Duration::from_secs(5))
                        .expect("release t1");
                    *lock_unpoisoned(&r1) = policy.clone();
                    lock_unpoisoned(&log1).push(policy.clone());
                },
            )
            .expect("t1 exclusion update")
        });

        t1_in_apply_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("t1 entered apply_runtime");

        let p2 = Arc::clone(&prefs);
        let w2 = Arc::clone(&prefs_writer);
        let d2 = dir.path().to_path_buf();
        let r2 = Arc::clone(&runtime_policy);
        let log2 = Arc::clone(&applied_log);
        let t2_applied_flag = Arc::clone(&t2_applied);
        let t2 = std::thread::spawn(move || {
            let _ = t2_started_tx.send(());
            mutate_privacy_prefs_transactional(
                &p2,
                &w2,
                &d2,
                |prefs| {
                    prefs.capture_enabled = false;
                },
                |policy| {
                    t2_applied_flag.store(true, Ordering::SeqCst);
                    *lock_unpoisoned(&r2) = policy.clone();
                    lock_unpoisoned(&log2).push(policy.clone());
                },
            )
            .expect("t2 capture disable")
        });

        t2_started_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("t2 started");
        // Give t2 time to attempt acquiring prefs_writer — it MUST remain blocked until t1 finishes!
        std::thread::sleep(Duration::from_millis(40));
        assert!(
            !t2_applied.load(Ordering::SeqCst),
            "concurrent capture update must not overtake in-flight exclusion runtime apply"
        );

        release_t1_tx.send(()).expect("release t1");
        t1.join().expect("t1 panicked");
        t2.join().expect("t2 panicked");

        let log = lock_unpoisoned(&applied_log).clone();
        assert_eq!(log.len(), 2);
        assert!(log[0].capture_enabled);
        assert_eq!(log[0].excluded_app_substrings, vec!["1Password"]);
        assert!(!log[1].capture_enabled);
        assert_eq!(log[1].excluded_app_substrings, vec!["1Password"]);

        let policy_key = |p: &PrivacyPolicyConfig| {
            (
                p.capture_enabled,
                p.excluded_app_ids.clone(),
                p.excluded_app_substrings.clone(),
            )
        };

        let persisted: DesktopPrefs =
            serde_json::from_str(&std::fs::read_to_string(dir.path().join("desktop_prefs.json")).unwrap())
                .unwrap();
        let active = lock_unpoisoned(&runtime_policy).clone();
        assert_eq!(
            policy_key(&active),
            policy_key(&privacy_policy_from_prefs(&persisted))
        );
        assert_eq!(
            policy_key(&active),
            policy_key(&privacy_policy_from_prefs(&read_unpoisoned(&prefs)))
        );
        assert!(!active.capture_enabled);
        assert_eq!(active.excluded_app_substrings, vec!["1Password"]);

        // Part 2: Concurrent multi-round barrier stress test racing capture toggles and exclusion
        // updates — runtime policy must ALWAYS match persisted disk & in-memory prefs.
        for round in 0..24 {
            let barrier = Arc::new(Barrier::new(2));
            let b_cap = Arc::clone(&barrier);
            let p_cap = Arc::clone(&prefs);
            let w_cap = Arc::clone(&prefs_writer);
            let d_cap = dir.path().to_path_buf();
            let r_cap = Arc::clone(&runtime_policy);
            let next_capture = round % 2 == 0;
            let cap_thread = std::thread::spawn(move || {
                b_cap.wait();
                mutate_privacy_prefs_transactional(
                    &p_cap,
                    &w_cap,
                    &d_cap,
                    |prefs| {
                        prefs.capture_enabled = next_capture;
                    },
                    |policy| {
                        *lock_unpoisoned(&r_cap) = policy.clone();
                    },
                )
                .expect("capture toggle")
            });

            let b_exc = Arc::clone(&barrier);
            let p_exc = Arc::clone(&prefs);
            let w_exc = Arc::clone(&prefs_writer);
            let d_exc = dir.path().to_path_buf();
            let r_exc = Arc::clone(&runtime_policy);
            let next_excluded = vec![format!("VaultApp-{round}")];
            let exc_thread = std::thread::spawn(move || {
                b_exc.wait();
                mutate_privacy_prefs_transactional(
                    &p_exc,
                    &w_exc,
                    &d_exc,
                    |prefs| {
                        prefs.excluded_apps = next_excluded;
                    },
                    |policy| {
                        *lock_unpoisoned(&r_exc) = policy.clone();
                    },
                )
                .expect("exclusion update")
            });

            cap_thread.join().unwrap();
            exc_thread.join().unwrap();

            let disk_prefs: DesktopPrefs = serde_json::from_str(
                &std::fs::read_to_string(dir.path().join("desktop_prefs.json")).unwrap(),
            )
            .unwrap();
            let mem_policy = privacy_policy_from_prefs(&read_unpoisoned(&prefs));
            let disk_policy = privacy_policy_from_prefs(&disk_prefs);
            let active_policy = lock_unpoisoned(&runtime_policy).clone();
            assert_eq!(policy_key(&active_policy), policy_key(&disk_policy));
            assert_eq!(policy_key(&active_policy), policy_key(&mem_policy));
        }
    }

    #[test]
    fn ma_concurrent_and_omitted_native_host_registration_preserves_latest_ids_and_manifest_consistency(
    ) {
        let dir = tempfile::tempdir().unwrap();
        let old_id = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string();
        let new_id = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_string();
        let third_id = "cccccccccccccccccccccccccccccccc".to_string();

        let initial = DesktopPrefs {
            native_host_extension_ids: vec![old_id.clone()],
            ..DesktopPrefs::default()
        };
        write_desktop_prefs_to_dir(dir.path(), &initial).unwrap();

        let prefs = Arc::new(RwLock::new(initial));
        let prefs_writer = Arc::new(Mutex::new(()));
        let manifest_path = dir.path().join("chromium-manifest.json");

        let write_test_manifest = |manifest_file: &Path, ids: &[String]| {
            let normalized = otp_bridge::normalize_chrome_extension_ids(ids)?;
            let (chromium, _) = otp_bridge::build_native_host_manifests(
                Path::new("/usr/local/bin/unisync-native-host"),
                &normalized,
            );
            std::fs::write(manifest_file, serde_json::to_vec_pretty(&chromium).unwrap())
                .map_err(|e| e.to_string())?;
            Ok(otp_bridge::NativeHostRegistrationDto {
                host_name: otp_bridge::NATIVE_HOST_NAME.to_string(),
                registered: true,
                launcher_path: "/usr/local/bin/unisync-native-host".to_string(),
                unisync_binary: None,
                registered_browsers: vec!["Chrome".into()],
                manifest_paths: vec![manifest_file.to_string_lossy().to_string()],
                chrome_extension_ids: normalized,
                warning: None,
            })
        };

        // Part 1: Explicit registration with `new_id` pauses inside manifest writing while a
        // concurrent omitted (`None`) registration starts. Because reading omitted IDs and
        // writing manifests both occur inside `prefs_writer`, the omitted call sees `new_id`
        // (never restoring superseded `old_id`).
        let (entered_tx, entered_rx) = std::sync::mpsc::sync_channel::<()>(1);
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let (omitted_started_tx, omitted_started_rx) = std::sync::mpsc::sync_channel::<()>(1);

        let p1 = Arc::clone(&prefs);
        let w1 = Arc::clone(&prefs_writer);
        let d1 = dir.path().to_path_buf();
        let m1 = manifest_path.clone();
        let id_for_t1 = new_id.clone();
        let t_explicit = std::thread::spawn(move || {
            register_browser_native_host_transactional(
                &p1,
                &w1,
                &d1,
                Some(vec![id_for_t1]),
                |_, ids| {
                    let _ = entered_tx.send(());
                    release_rx
                        .recv_timeout(Duration::from_secs(5))
                        .expect("release explicit registration");
                    write_test_manifest(&m1, ids)
                },
            )
            .expect("explicit registration succeeds")
        });

        entered_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("explicit registration entered prefs_writer");

        let p2 = Arc::clone(&prefs);
        let w2 = Arc::clone(&prefs_writer);
        let d2 = dir.path().to_path_buf();
        let m2 = manifest_path.clone();
        let t_omitted = std::thread::spawn(move || {
            let _ = omitted_started_tx.send(());
            register_browser_native_host_transactional(&p2, &w2, &d2, None, |_, ids| {
                write_test_manifest(&m2, ids)
            })
            .expect("omitted registration succeeds")
        });

        omitted_started_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("omitted registration started");
        std::thread::sleep(Duration::from_millis(30));
        release_tx.send(()).expect("release explicit registration");

        let res_explicit = t_explicit.join().expect("explicit thread panicked");
        let res_omitted = t_omitted.join().expect("omitted thread panicked");

        assert_eq!(res_explicit.chrome_extension_ids, vec![new_id.clone()]);
        assert_eq!(
            res_omitted.chrome_extension_ids,
            vec![new_id.clone()],
            "omitted registration must read latest IDs inside prefs_writer instead of stale pre-lock IDs"
        );
        assert_eq!(
            read_unpoisoned(&prefs).native_host_extension_ids,
            vec![new_id.clone()]
        );
        let saved: DesktopPrefs = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join("desktop_prefs.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(saved.native_host_extension_ids, vec![new_id.clone()]);
        let manifest_json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&manifest_path).unwrap()).unwrap();
        assert_eq!(
            manifest_json["allowed_origins"],
            serde_json::json!([format!("chrome-extension://{new_id}/")])
        );

        // Part 2: Concurrent explicit registrations never desync manifest from persisted prefs.
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let b_a = Arc::clone(&barrier);
        let p_a = Arc::clone(&prefs);
        let w_a = Arc::clone(&prefs_writer);
        let d_a = dir.path().to_path_buf();
        let m_a = manifest_path.clone();
        let id_a = new_id.clone();
        let ta = std::thread::spawn(move || {
            b_a.wait();
            register_browser_native_host_transactional(&p_a, &w_a, &d_a, Some(vec![id_a]), |_, ids| {
                write_test_manifest(&m_a, ids)
            })
            .unwrap()
        });

        let b_b = Arc::clone(&barrier);
        let p_b = Arc::clone(&prefs);
        let w_b = Arc::clone(&prefs_writer);
        let d_b = dir.path().to_path_buf();
        let m_b = manifest_path.clone();
        let id_b = third_id.clone();
        let tb = std::thread::spawn(move || {
            b_b.wait();
            register_browser_native_host_transactional(&p_b, &w_b, &d_b, Some(vec![id_b]), |_, ids| {
                write_test_manifest(&m_b, ids)
            })
            .unwrap()
        });

        ta.join().unwrap();
        tb.join().unwrap();

        let saved_after: DesktopPrefs = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join("desktop_prefs.json")).unwrap(),
        )
        .unwrap();
        let mem_ids = read_unpoisoned(&prefs).native_host_extension_ids.clone();
        assert_eq!(saved_after.native_host_extension_ids, mem_ids);
        assert_eq!(mem_ids.len(), 1);
        let expected_origin = format!("chrome-extension://{}/", mem_ids[0]);
        let manifest_after: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&manifest_path).unwrap()).unwrap();
        assert_eq!(
            manifest_after["allowed_origins"],
            serde_json::json!([expected_origin]),
            "on-disk manifest allowed_origins must always match persisted preferences"
        );
    }

    #[test]
    fn md_autostart_validation_covers_windows_macos_linux_valid_empty_obsolete_missing_and_io_error()
    {
        let dir = tempfile::tempdir().unwrap();

        // --- 1. Windows registry command validation & probe outcomes ---
        let win_exe = Path::new(r"C:\Program Files\UniSync\UniSync.exe");
        assert!(validate_windows_autostart_command(
            r#""C:\Program Files\UniSync\UniSync.exe" --minimized"#,
            win_exe
        ));
        assert!(validate_windows_autostart_command(
            r#""\\?\c:\program files\unisync\unisync.exe" --minimized"#,
            win_exe
        ));
        assert!(validate_windows_autostart_command(
            r"C:\UniSync\UniSync.exe --minimized",
            Path::new(r"C:\UniSync\UniSync.exe")
        ));
        // Empty, whitespace, unclosed quote, or obsolete/different executable -> false.
        assert!(!validate_windows_autostart_command("", win_exe));
        assert!(!validate_windows_autostart_command("   ", win_exe));
        assert!(!validate_windows_autostart_command(r#""" --minimized"#, win_exe));
        assert!(!validate_windows_autostart_command(
            r#""C:\Program Files\UniSync\UniSync.exe"#,
            win_exe
        ));
        assert!(!validate_windows_autostart_command(
            r#""C:\OldInstall\UniSync.exe" --minimized"#,
            win_exe
        ));
        assert!(!validate_windows_autostart_command(
            r#""C:\Windows\System32\notepad.exe""#,
            win_exe
        ));

        assert_eq!(
            evaluate_windows_autostart_probe(
                Ok(Some(r#""C:\Program Files\UniSync\UniSync.exe" --minimized"#.into())),
                win_exe
            ),
            Some(true)
        );
        assert_eq!(
            evaluate_windows_autostart_probe(Ok(Some(String::new())), win_exe),
            Some(false)
        );
        assert_eq!(
            evaluate_windows_autostart_probe(Ok(None), win_exe),
            Some(false)
        );
        assert_eq!(
            evaluate_windows_autostart_probe(
                Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "missing Run value"
                )),
                win_exe
            ),
            Some(false)
        );
        assert_eq!(
            evaluate_windows_autostart_probe(
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "registry access denied"
                )),
                win_exe
            ),
            None
        );

        // --- 2. macOS LaunchAgent .plist validation & file/IO-error outcomes ---
        let mac_bundle_exe = Path::new("/Applications/UniSync.app/Contents/MacOS/UniSync");
        let valid_bundle_plist = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>com.unisync.desktop</string>
    <key>ProgramArguments</key>
    <array>
        <string>/usr/bin/open</string>
        <string>-g</string>
        <string>-a</string>
        <string>/Applications/UniSync.app</string>
        <string>--args</string>
        <string>--minimized</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
</dict>
</plist>"#;
        let plist_path = dir.path().join("com.unisync.desktop.plist");

        // Missing plist -> Some(false)
        assert_eq!(
            detect_file_autostart_enabled(
                &plist_path,
                mac_bundle_exe,
                validate_macos_launch_agent_plist
            ),
            Some(false)
        );
        // Valid bundle plist -> Some(true)
        std::fs::write(&plist_path, valid_bundle_plist).unwrap();
        assert_eq!(
            detect_file_autostart_enabled(
                &plist_path,
                mac_bundle_exe,
                validate_macos_launch_agent_plist
            ),
            Some(true)
        );
        // Valid standalone binary plist -> Some(true)
        let mac_bin_exe = Path::new("/usr/local/bin/unisync-desktop");
        let valid_bin_plist = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
    <key>Label</key><string>com.unisync.desktop</string>
    <key>ProgramArguments</key><array><string>/usr/local/bin/unisync-desktop</string><string>--minimized</string></array>
    <key>RunAtLoad</key><true/>
</dict></plist>"#;
        assert!(validate_macos_launch_agent_plist(valid_bin_plist, mac_bin_exe));

        // Empty plist -> Some(false)
        std::fs::write(&plist_path, "").unwrap();
        assert_eq!(
            detect_file_autostart_enabled(
                &plist_path,
                mac_bundle_exe,
                validate_macos_launch_agent_plist
            ),
            Some(false)
        );
        // Obsolete bundle path -> Some(false)
        std::fs::write(
            &plist_path,
            valid_bundle_plist.replace("/Applications/UniSync.app", "/Applications/OldUniSync.app"),
        )
        .unwrap();
        assert_eq!(
            detect_file_autostart_enabled(
                &plist_path,
                mac_bundle_exe,
                validate_macos_launch_agent_plist
            ),
            Some(false)
        );
        // Disabled or RunAtLoad=false -> false
        assert!(!validate_macos_launch_agent_plist(
            &valid_bundle_plist.replace("<true/>", "<false/>"),
            mac_bundle_exe
        ));
        assert!(!validate_macos_launch_agent_plist(
            &valid_bundle_plist.replace(
                "<key>RunAtLoad</key>",
                "<key>Disabled</key><true/><key>RunAtLoad</key>"
            ),
            mac_bundle_exe
        ));
        // Permission / IO error -> None (unavailable)
        assert_eq!(
            evaluate_autostart_read_result(
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "EACCES"
                )),
                mac_bundle_exe,
                validate_macos_launch_agent_plist
            ),
            None
        );

        // --- 3. Linux XDG .desktop entry validation & file/IO-error outcomes ---
        let linux_exe = Path::new("/usr/bin/unisync-desktop");
        let desktop_path = dir.path().join("unisync.desktop");

        // Missing .desktop -> Some(false)
        assert_eq!(
            detect_file_autostart_enabled(&desktop_path, linux_exe, validate_linux_desktop_entry),
            Some(false)
        );
        // Valid .desktop -> Some(true)
        let valid_desktop = "[Desktop Entry]\nType=Application\nName=UniSync\nExec=/usr/bin/unisync-desktop --minimized\nX-GNOME-Autostart-enabled=true\n";
        std::fs::write(&desktop_path, valid_desktop).unwrap();
        assert_eq!(
            detect_file_autostart_enabled(&desktop_path, linux_exe, validate_linux_desktop_entry),
            Some(true)
        );
        // Valid quoted Exec= with spaces, %, and $ escaping -> Some(true)
        let escaped_linux_exe = Path::new("/opt/My Apps/UniSync 100%/$bin/unisync");
        let escaped_desktop = "[Desktop Entry]\nType=Application\nName=UniSync\nExec=\"/opt/My Apps/UniSync 100%%/\\$bin/unisync\" --minimized\nX-GNOME-Autostart-enabled=true\n";
        assert!(validate_linux_desktop_entry(
            escaped_desktop,
            escaped_linux_exe
        ));
        // Empty .desktop -> Some(false)
        std::fs::write(&desktop_path, "").unwrap();
        assert_eq!(
            detect_file_autostart_enabled(&desktop_path, linux_exe, validate_linux_desktop_entry),
            Some(false)
        );
        // Obsolete executable -> Some(false)
        std::fs::write(
            &desktop_path,
            "[Desktop Entry]\nType=Application\nExec=/opt/old/unisync-desktop --minimized\nX-GNOME-Autostart-enabled=true\n",
        )
        .unwrap();
        assert_eq!(
            detect_file_autostart_enabled(&desktop_path, linux_exe, validate_linux_desktop_entry),
            Some(false)
        );
        // Hidden=true or X-GNOME-Autostart-enabled=false or invalid Type -> false
        assert!(!validate_linux_desktop_entry(
            "[Desktop Entry]\nType=Application\nExec=/usr/bin/unisync-desktop\nHidden=true\n",
            linux_exe
        ));
        assert!(!validate_linux_desktop_entry(
            "[Desktop Entry]\nType=Application\nExec=/usr/bin/unisync-desktop\nX-GNOME-Autostart-enabled=false\n",
            linux_exe
        ));
        assert!(!validate_linux_desktop_entry(
            "[Desktop Entry]\nType=Link\nExec=/usr/bin/unisync-desktop\n",
            linux_exe
        ));
        // NotFound -> Some(false), PermissionDenied -> None
        assert_eq!(
            evaluate_autostart_read_result(
                Err(std::io::Error::new(std::io::ErrorKind::NotFound, "ENOENT")),
                linux_exe,
                validate_linux_desktop_entry
            ),
            Some(false)
        );
        assert_eq!(
            evaluate_autostart_read_result(
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "EACCES"
                )),
                linux_exe,
                validate_linux_desktop_entry
            ),
            None
        );
    }

    #[test]
    fn linux_autostart_validates_desktop_entry_and_exec_escapes() {
        let entry = r#"[Desktop Entry]
Type=Application
Exec="/opt/My\sApps/Uni\\\\Sync 100%%/\\$bin\\`\\".AppImage" --minimized
"#;
        let expected = Path::new(concat!(r#"/opt/My Apps/Uni\Sync 100%/$bin"#, "\x60\".AppImage"));
        assert!(validate_linux_desktop_entry(entry, expected));
        assert!(!validate_linux_desktop_entry(
            entry,
            Path::new(concat!(r#"/opt/My Apps/Uni\\Sync 100%/$bin"#, "\x60\".AppImage"))
        ));

        let legacy = r#"[Desktop Entry]
Type=Application
Exec="/opt/Uni\\Sync/\$bin.AppImage" --minimized
"#;
        assert!(validate_linux_desktop_entry(
            legacy,
            Path::new(r"/opt/Uni\Sync/$bin.AppImage")
        ));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_autostart_targets_the_appimage_instead_of_its_mount() {
        let appimage = Path::new(r"/opt/My Apps/Uni\Sync 100%/$bin.AppImage");
        let mounted_exe = Path::new("/tmp/.mount_UniSync/usr/bin/unisync-desktop");
        assert_eq!(
            linux_autostart_executable(Some(appimage.as_os_str().to_owned()), || {
                panic!("an absolute APPIMAGE path should not need current_exe")
            })
            .unwrap(),
            appimage
        );
        for invalid_appimage in [None, Some("relative.AppImage".into())] {
            assert_eq!(
                linux_autostart_executable(invalid_appimage, || Ok(mounted_exe.to_path_buf()))
                    .unwrap(),
                mounted_exe
            );
        }
        let entry =
            unisync_platform_linux::render_xdg_autostart_desktop_entry(appimage.to_str().unwrap())
                .unwrap();
        assert!(validate_linux_desktop_entry(&entry, appimage));
        assert!(!validate_linux_desktop_entry(&entry, mounted_exe));
    }

    #[test]
    fn md_macos_plist_validator_strips_comments_parses_structurally_and_handles_unicode_and_entities()
    {
        let bin_exe = Path::new("/usr/local/bin/unisync-desktop");

        // 1. XML comments: obsolete executable in ProgramArguments while current exe appears in a comment -> false.
        let commented_current_exe_plist = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>com.unisync.desktop</string>
    <!-- <key>ProgramArguments</key><array><string>/usr/local/bin/unisync-desktop</string></array> -->
    <key>ProgramArguments</key>
    <array>
        <!-- <string>/usr/local/bin/unisync-desktop</string> -->
        <string>/opt/old/unisync-desktop</string>
        <string>--minimized</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
</dict>
</plist>"#;
        assert!(!validate_macos_launch_agent_plist(
            commented_current_exe_plist,
            bin_exe
        ));

        // Unclosed XML comments (including `<!-->` and `<!--->`) -> false without panicking.
        for unclosed in [
            r#"<plist version="1.0"><dict>
                <!-- unclosed comment
                <key>Label</key><string>com.unisync.desktop</string>
                <key>Program</key><string>/usr/local/bin/unisync-desktop</string>
                <key>RunAtLoad</key><true/>
            </dict></plist>"#,
            r#"<plist version="1.0"><dict>
                <key>Label</key><string>com.unisync.desktop</string>
                <key>Program</key><string>/usr/local/bin/unisync-desktop</string>
                <key>RunAtLoad</key><true/>
                <!-- trailing unclosed 日本語
            </dict></plist>"#,
            r#"<plist version="1.0"><dict><!--><key>Label</key><string>com.unisync.desktop</string><key>Program</key><string>/usr/local/bin/unisync-desktop</string><key>RunAtLoad</key><true/></dict></plist>"#,
            r#"<plist version="1.0"><dict><!---><key>Label</key><string>com.unisync.desktop</string><key>Program</key><string>/usr/local/bin/unisync-desktop</string><key>RunAtLoad</key><true/></dict></plist>"#,
        ] {
            assert!(!validate_macos_launch_agent_plist(unclosed, bin_exe));
        }

        // Commented-out Disabled=true and commented-out obsolete ProgramArguments do NOT invalidate a valid plist.
        let valid_with_comments = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>com.unisync.desktop</string>
    <!-- <key>Disabled</key><true/> -->
    <!-- <key>ProgramArguments</key><array><string>/opt/obsolete/unisync</string></array> -->
    <key>ProgramArguments</key>
    <array>
        <string>/usr/local/bin/unisync-desktop</string>
        <string>--minimized</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
</dict>
</plist>"#;
        assert!(validate_macos_launch_agent_plist(
            valid_with_comments,
            bin_exe
        ));

        // Nested dict keys and unrelated string elements must NOT spoof top-level Program/Disabled/ProgramArguments.
        let spoofed_nested_plist = r#"<plist version="1.0">
<dict>
    <key>Label</key><string>com.unisync.desktop</string>
    <key>StandardOutPath</key><string>/usr/local/bin/unisync-desktop</string>
    <key>EnvironmentVariables</key>
    <dict>
        <key>Program</key><string>/usr/local/bin/unisync-desktop</string>
        <key>Disabled</key><true/>
    </dict>
    <key>ProgramArguments</key>
    <array>
        <string>/opt/obsolete/unisync-desktop</string>
        <string>/usr/local/bin/unisync-desktop</string>
    </array>
    <key>RunAtLoad</key><true/>
</dict>
</plist>"#;
        assert!(!validate_macos_launch_agent_plist(
            spoofed_nested_plist,
            bin_exe
        ));

        let nested_disabled_valid_top_level = r#"<plist version="1.0">
<dict>
    <key>Label</key><string>com.unisync.desktop</string>
    <key>EnvironmentVariables</key>
    <dict>
        <key>Disabled</key><true/>
    </dict>
    <key>Program</key><string>/usr/local/bin/unisync-desktop</string>
    <key>RunAtLoad</key><true/>
</dict>
</plist>"#;
        assert!(validate_macos_launch_agent_plist(
            nested_disabled_valid_top_level,
            bin_exe
        ));

        // 2. `<key>Program</key><string>...</string>` valid and obsolete cases.
        let valid_program_key = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
    <key>Label</key><string>com.unisync.desktop</string>
    <key>Program</key><string>/usr/local/bin/unisync-desktop</string>
    <key>RunAtLoad</key><true/>
</dict>
</plist>"#;
        assert!(validate_macos_launch_agent_plist(
            valid_program_key,
            bin_exe
        ));

        let obsolete_program_key = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
    <key>Label</key><string>com.unisync.desktop</string>
    <key>Program</key><string>/opt/obsolete/unisync-desktop</string>
    <key>RunAtLoad</key><true/>
</dict>
</plist>"#;
        assert!(!validate_macos_launch_agent_plist(
            obsolete_program_key,
            bin_exe
        ));

        // When both Program and ProgramArguments exist, launchd executes Program, not ProgramArguments[0].
        let obsolete_program_with_current_argv = r#"<plist version="1.0">
<dict>
    <key>Label</key><string>com.unisync.desktop</string>
    <key>Program</key><string>/opt/obsolete/unisync-desktop</string>
    <key>ProgramArguments</key>
    <array>
        <string>/usr/local/bin/unisync-desktop</string>
        <string>--minimized</string>
    </array>
    <key>RunAtLoad</key><true/>
</dict>
</plist>"#;
        assert!(!validate_macos_launch_agent_plist(
            obsolete_program_with_current_argv,
            bin_exe
        ));

        // Program=/usr/bin/open + ProgramArguments with -a bundle works, and args after `--args` cannot spoof `-a`.
        let mac_bundle_exe = Path::new("/Applications/UniSync.app/Contents/MacOS/UniSync");
        let valid_program_open = r#"<plist version="1.0">
<dict>
    <key>Label</key><string>com.unisync.desktop</string>
    <key>Program</key><string>/usr/bin/open</string>
    <key>ProgramArguments</key>
    <array>
        <string>/usr/bin/open</string>
        <string>-g</string>
        <string>-a</string>
        <string>/Applications/UniSync.app</string>
        <string>--args</string>
        <string>--minimized</string>
    </array>
    <key>RunAtLoad</key><true/>
</dict>
</plist>"#;
        assert!(validate_macos_launch_agent_plist(
            valid_program_open,
            mac_bundle_exe
        ));

        let spoofed_after_args_open = r#"<plist version="1.0">
<dict>
    <key>Label</key><string>com.unisync.desktop</string>
    <key>ProgramArguments</key>
    <array>
        <string>/usr/bin/open</string>
        <string>-a</string>
        <string>/Applications/OldUniSync.app</string>
        <string>--args</string>
        <string>-a</string>
        <string>/Applications/UniSync.app</string>
    </array>
    <key>RunAtLoad</key><true/>
</dict>
</plist>"#;
        assert!(!validate_macos_launch_agent_plist(
            spoofed_after_args_open,
            mac_bundle_exe
        ));

        // 3. Unicode path components in valid and invalid `.app` bundle paths (no panics!).
        let jp_bundle_exe = Path::new("/Applications/ÜniSync/日本語.app/Contents/MacOS/unisync");
        assert_eq!(
            enclosing_macos_app_bundle_path(jp_bundle_exe).as_deref(),
            Some("/Applications/ÜniSync/日本語.app")
        );
        assert_eq!(
            enclosing_macos_app_bundle_path(Path::new(
                r"\Applications\ÜniSync\日本語.app\Contents\MacOS\unisync"
            ))
            .as_deref(),
            Some("/Applications/ÜniSync/日本語.app")
        );
        let cafe_bundle_exe = Path::new("/Users/café/UniSync.app/Contents/MacOS/UniSync");
        assert_eq!(
            enclosing_macos_app_bundle_path(cafe_bundle_exe).as_deref(),
            Some("/Users/café/UniSync.app")
        );
        assert_eq!(
            enclosing_macos_app_bundle_path(Path::new(
                "/Users/café/日本語.APP/Contents/MacOS/unisync"
            ))
            .as_deref(),
            Some("/Users/café/日本語.APP")
        );
        // Short multi-byte segments, non-.app Unicode paths, and dotfile `.app` must return None without panicking.
        for non_bundle in [
            Path::new("/éx/bin"),
            Path::new("/ééx/bin"),
            Path::new("/日本語/bin"),
            Path::new("/aéaé/bin"),
            Path::new("/Applications/.app/Contents/MacOS/unisync"),
        ] {
            assert_eq!(enclosing_macos_app_bundle_path(non_bundle), None);
        }

        let jp_open_plist = r#"<plist version="1.0"><dict>
            <key>Label</key><string>com.unisync.desktop</string>
            <key>ProgramArguments</key>
            <array>
                <string>/usr/bin/open</string>
                <string>-a</string>
                <string>/Applications/ÜniSync/日本語.app</string>
            </array>
            <key>RunAtLoad</key><true/>
        </dict></plist>"#;
        assert!(validate_macos_launch_agent_plist(
            jp_open_plist,
            jp_bundle_exe
        ));
        assert!(!validate_macos_launch_agent_plist(
            jp_open_plist,
            cafe_bundle_exe
        ));

        let short_unicode_exe = Path::new("/éx/bin");
        let short_unicode_plist = r#"<plist version="1.0"><dict>
            <key>Label</key><string>com.unisync.desktop</string>
            <key>Program</key><string>/éx/bin</string>
            <key>RunAtLoad</key><true/>
        </dict></plist>"#;
        assert!(validate_macos_launch_agent_plist(
            short_unicode_plist,
            short_unicode_exe
        ));
        assert!(!validate_macos_launch_agent_plist(
            short_unicode_plist,
            Path::new("/日本語/bin")
        ));

        // 4. Single-pass XML entity unescaping and entities in valid executable paths.
        assert_eq!(xml_unescape("&amp;lt;"), "&lt;");
        assert_eq!(xml_unescape("&amp;amp;"), "&amp;");
        assert_eq!(
            xml_unescape("AT&amp;T &apos;UniSync&apos; &lt;v1&gt; &quot;app&quot;"),
            "AT&T 'UniSync' <v1> \"app\""
        );

        let entity_bundle_exe =
            Path::new("/Applications/AT&T's UniSync.app/Contents/MacOS/UniSync");
        let entity_open_plist = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
    <key>Label</key><string>com.unisync.desktop</string>
    <key>ProgramArguments</key>
    <array>
        <string>/usr/bin/open</string>
        <string>-g</string>
        <string>-a</string>
        <string>/Applications/AT&amp;T&apos;s UniSync.app</string>
        <string>--args</string>
        <string>--minimized</string>
    </array>
    <key>RunAtLoad</key><true/>
</dict>
</plist>"#;
        assert!(validate_macos_launch_agent_plist(
            entity_open_plist,
            entity_bundle_exe
        ));

        let entity_program_exe = Path::new("/opt/AT&T's Tools/UniSync &lt;bin&gt;/unisync");
        let entity_program_plist = r#"<plist version="1.0">
<dict>
    <key>Label</key><string>com.unisync.desktop</string>
    <key>Program</key>
    <string>/opt/AT&amp;T&apos;s Tools/UniSync &amp;lt;bin&amp;gt;/unisync</string>
    <key>RunAtLoad</key><true/>
</dict>
</plist>"#;
        assert!(validate_macos_launch_agent_plist(
            entity_program_plist,
            entity_program_exe
        ));
        // Must NOT double-unescape `&amp;lt;` into `<`.
        assert!(!validate_macos_launch_agent_plist(
            entity_program_plist,
            Path::new("/opt/AT&T's Tools/UniSync <bin>/unisync")
        ));
    }

    #[tokio::test]
    async fn evaluate_live_otp_delivery_rejects_disabled_consumed_burned_and_dismissed_otps() {
        let (_dir, engine) = test_engine("OTP-Live-Eligibility", PlatformKind::Windows).await;
        let hud_dismissed = Mutex::new(HashSet::new());
        let capture_code = |code: &str| {
            let eng = Arc::clone(&engine);
            let msg = format!("Your GitHub verification code is {code}");
            async move {
                eng.capture_otp(OtpCaptureInput {
                    raw_text: msg,
                    title: Some("GitHub".into()),
                    sender: Some("GitHub".into()),
                    app_id: Some("com.apple.MobileSMS".into()),
                    app_name: Some("Messages".into()),
                    channel: unisync_protocol::OtpChannel::Sms,
                    received_at_ms: 0,
                })
                .await
                .expect("capture otp")
                .expect("otp stored")
            }
        };

        let otp_disabled = capture_code("112233").await;
        let otp_consumed = capture_code("223344").await;
        let otp_burned = capture_code("334455").await;
        let otp_dismissed = capture_code("445566").await;
        let otp_hud_dismissed = capture_code("556677").await;

        // 1. Live active unconsumed OTP is eligible with live config flags.
        let ok = evaluate_live_otp_delivery(&engine, &hud_dismissed, otp_disabled.id, true)
            .expect("active unconsumed OTP must be eligible");
        assert!(ok.auto_copy);
        assert!(
            !current_otp_settings(&engine, &hud_dismissed, otp_disabled.id)
                .unwrap()
                .mask_by_default
        );

        // 2. Respects `allow_auto_copy = false` even when `auto_copy_incoming` is true.
        let no_copy = evaluate_live_otp_delivery(&engine, &hud_dismissed, otp_disabled.id, false)
            .expect("active OTP remains eligible for announcement");
        assert!(!no_copy.auto_copy);

        // 3. Disabling OTP config rejects delivery immediately.
        engine
            .set_otp_config(OtpConfig {
                enabled: false,
                ..Default::default()
            })
            .expect("disable otp");
        assert!(
            evaluate_live_otp_delivery(&engine, &hud_dismissed, otp_disabled.id, true).is_none()
        );

        // Re-enable with `auto_copy_incoming = false` and `mask_by_default = true`.
        engine
            .set_otp_config(OtpConfig {
                enabled: true,
                auto_copy_incoming: false,
                mask_by_default: true,
                ..Default::default()
            })
            .expect("update otp cfg");
        let updated = evaluate_live_otp_delivery(&engine, &hud_dismissed, otp_disabled.id, true)
            .expect("re-enabled OTP must use fresh config");
        assert!(!updated.auto_copy);
        assert!(
            current_otp_settings(&engine, &hud_dismissed, otp_disabled.id)
                .unwrap()
                .mask_by_default
        );

        // 4. Consuming (without burn), burning, dismissing, and HUD-dismissing each invalidate live eligibility.
        assert!(engine.consume_otp(otp_consumed.id, false).await.expect("consume"));
        assert!(
            evaluate_live_otp_delivery(&engine, &hud_dismissed, otp_consumed.id, true).is_none()
        );

        assert!(engine.consume_otp(otp_burned.id, true).await.expect("burn"));
        assert!(evaluate_live_otp_delivery(&engine, &hud_dismissed, otp_burned.id, true).is_none());

        assert!(engine.dismiss_otp(otp_dismissed.id, false).await.expect("dismiss"));
        assert!(
            evaluate_live_otp_delivery(&engine, &hud_dismissed, otp_dismissed.id, true).is_none()
        );

        lock_unpoisoned(&hud_dismissed).insert(otp_hud_dismissed.id);
        assert!(
            evaluate_live_otp_delivery(&engine, &hud_dismissed, otp_hud_dismissed.id, true)
                .is_none(),
            "HUD-dismissed OTP must be rejected by evaluate_live_otp_delivery"
        );

        engine.shutdown();
    }

    #[tokio::test]
    async fn queued_otp_worker_rechecks_live_config_and_eligibility_behind_slow_clipboard_work() {
        let (_dir, engine) = test_engine("OTP-Queued-Worker", PlatformKind::Windows).await;
        let hud_dismissed = Arc::new(Mutex::new(HashSet::new()));
        let paste_lock = Arc::new(tokio::sync::Mutex::new(()));
        let shutting_down = Arc::new(AtomicBool::new(false));

        let capture_code = |code: &str| {
            let eng = Arc::clone(&engine);
            let msg = format!("Your Stripe login code is {code}");
            async move {
                eng.capture_otp(OtpCaptureInput {
                    raw_text: msg,
                    title: Some("Stripe".into()),
                    sender: Some("Stripe".into()),
                    app_id: Some("com.apple.MobileSMS".into()),
                    app_name: Some("Messages".into()),
                    channel: unisync_protocol::OtpChannel::Sms,
                    received_at_ms: 0,
                })
                .await
                .expect("capture otp")
                .expect("otp stored")
            }
        };

        let otp_first_slow = capture_code("100001").await;
        let otp_when_disabled = capture_code("100002").await;
        let otp_when_consumed = capture_code("100003").await;
        let otp_when_dismissed = capture_code("100004").await;
        let otp_when_hud_dismissed = capture_code("100007").await;
        let otp_when_auto_copy_toggled = capture_code("100005").await;
        let otp_blocked_on_paste_lock = capture_code("100006").await;
        let otp_invalidated_mid_copy = capture_code("100008").await;
        let otp_mask_toggled_mid_copy = capture_code("100009").await;

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<OtpClipboardWork>();
        let copied_ids = Arc::new(Mutex::new(Vec::<Uuid>::new()));
        let emitted = Arc::new(Mutex::new(Vec::<OtpArrivalEventDto>::new()));
        let outcomes = Arc::new(Mutex::new(Vec::<IncomingOtpWorkOutcome>::new()));

        let first_started = Arc::new(tokio::sync::Notify::new());
        let release_first = Arc::new(tokio::sync::Notify::new());
        let mid_copy_started = Arc::new(tokio::sync::Notify::new());
        let release_mid_copy = Arc::new(tokio::sync::Notify::new());
        let mask_copy_started = Arc::new(tokio::sync::Notify::new());
        let release_mask_copy = Arc::new(tokio::sync::Notify::new());

        // Spawn a FIFO worker replicating the production OTP clipboard worker loop.
        let worker = {
            let eng = Arc::clone(&engine);
            let hd = Arc::clone(&hud_dismissed);
            let pl = Arc::clone(&paste_lock);
            let sd = Arc::clone(&shutting_down);
            let copied_ids = Arc::clone(&copied_ids);
            let emitted = Arc::clone(&emitted);
            let outcomes = Arc::clone(&outcomes);
            let first_started = Arc::clone(&first_started);
            let release_first = Arc::clone(&release_first);
            let mid_copy_started = Arc::clone(&mid_copy_started);
            let release_mid_copy = Arc::clone(&release_mid_copy);
            let mask_copy_started = Arc::clone(&mask_copy_started);
            let release_mask_copy = Arc::clone(&release_mask_copy);
            let slow_id = otp_first_slow.id;
            let mid_copy_id = otp_invalidated_mid_copy.id;
            let mask_copy_id = otp_mask_toggled_mid_copy.id;
            tokio::spawn(async move {
                while let Some(work) = rx.recv().await {
                    if let OtpClipboardWork::IncomingOtp {
                        item_id,
                        origin_device_name,
                        allow_auto_copy,
                    } = work
                    {
                        let copied_ids_c = Arc::clone(&copied_ids);
                        let emitted_c = Arc::clone(&emitted);
                        let first_started_c = Arc::clone(&first_started);
                        let release_first_c = Arc::clone(&release_first);
                        let mid_copy_started_c = Arc::clone(&mid_copy_started);
                        let release_mid_copy_c = Arc::clone(&release_mid_copy);
                        let mask_copy_started_c = Arc::clone(&mask_copy_started);
                        let release_mask_copy_c = Arc::clone(&release_mask_copy);
                        let outcome = execute_incoming_otp_work(
                            &eng,
                            &hd,
                            &pl,
                            &sd,
                            item_id,
                            origin_device_name,
                            allow_auto_copy,
                            move |rec| async move {
                                if rec.id == slow_id {
                                    first_started_c.notify_one();
                                    release_first_c.notified().await;
                                } else if rec.id == mid_copy_id {
                                    mid_copy_started_c.notify_one();
                                    release_mid_copy_c.notified().await;
                                } else if rec.id == mask_copy_id {
                                    mask_copy_started_c.notify_one();
                                    release_mask_copy_c.notified().await;
                                }
                                lock_unpoisoned(&copied_ids_c).push(rec.id);
                                Ok(())
                            },
                            move |payload| {
                                lock_unpoisoned(&emitted_c).push(payload);
                            },
                        )
                        .await;
                        lock_unpoisoned(&outcomes).push(outcome);
                    }
                }
            })
        };

        // Enqueue slow item #1 followed by 4 items queued behind it while OTP is still enabled.
        for rec in [
            &otp_first_slow,
            &otp_when_disabled,
            &otp_when_consumed,
            &otp_when_dismissed,
            &otp_when_hud_dismissed,
        ] {
            tx.send(OtpClipboardWork::IncomingOtp {
                item_id: rec.id,
                origin_device_name: "Pixel".into(),
                allow_auto_copy: true,
            })
            .expect("enqueue");
        }

        // Wait until item #1 is actively blocked inside its slow clipboard write.
        tokio::time::timeout(Duration::from_secs(3), first_started.notified())
            .await
            .expect("slow clipboard work started");

        // Mutate state WHILE items #2..#5 are queued behind item #1:
        // - Consume item #3 (without burn), dismiss item #4, HUD-dismiss item #5 via `hide_otp_pill`.
        // - Leave item #1 eligible so it still delivers, then disable OTP globally right after #1?
        //   Wait: disable OTP right now -> item #1's pre-emit re-check ALSO catches global disable!
        //   So to verify item #1 delivers while #2 is disabled, test #3/#4/#5 here first and
        //   disable OTP in the dedicated step right below!
        assert!(engine.consume_otp(otp_when_consumed.id, false).await.expect("consume"));
        assert!(engine.dismiss_otp(otp_when_dismissed.id, false).await.expect("dismiss"));
        lock_unpoisoned(&hud_dismissed).insert(otp_when_hud_dismissed.id);

        // Release slow item #1 so the worker drains items #1..#5 (item #2 is still enabled here,
        // wait: dismiss item #2 via `enabled = false` in a separate slow-copy wave below!).
        // Even better: release item #1 only after setting up #3/#4/#5; for #2 let's verify
        // global disable skips both #1's pre-emit AND #2's copy+emit cleanly!
        engine
            .set_otp_config(OtpConfig {
                enabled: false,
                ..Default::default()
            })
            .expect("disable otp while item #1 is mid-copy and #2..#5 are queued");

        release_first.notify_one();

        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if lock_unpoisoned(&outcomes).len() >= 5 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("worker drained first 5 items");

        {
            let outs = lock_unpoisoned(&outcomes);
            // Item #1 was invalidated mid-copy when OTP was disabled -> skipped BEFORE emit_arrival!
            assert_eq!(outs[0], IncomingOtpWorkOutcome::SkippedIneligible);
            // Queued items #2 (disabled), #3 (consumed), #4 (dismissed), #5 (HUD-dismissed) skipped
            // BEFORE copy and BEFORE emit_arrival!
            assert_eq!(outs[1], IncomingOtpWorkOutcome::SkippedIneligible);
            assert_eq!(outs[2], IncomingOtpWorkOutcome::SkippedIneligible);
            assert_eq!(outs[3], IncomingOtpWorkOutcome::SkippedIneligible);
            assert_eq!(outs[4], IncomingOtpWorkOutcome::SkippedIneligible);
            assert_eq!(*lock_unpoisoned(&copied_ids), vec![otp_first_slow.id]);
            assert!(
                lock_unpoisoned(&emitted).is_empty(),
                "disabling OTP mid-copy must suppress otp-arrival for in-flight and queued items"
            );
        }

        // Re-enable OTP with `auto_copy_incoming = false` and `mask_by_default = true`:
        // - Queued `otp_when_hud_dismissed` STILL gets rejected (not copied, not emitted).
        // - `otp_when_auto_copy_toggled` does NOT copy to clipboard, and DOES announce with live
        //   `mask_by_default = true`.
        engine
            .set_otp_config(OtpConfig {
                enabled: true,
                auto_copy_incoming: false,
                mask_by_default: true,
                ..Default::default()
            })
            .expect("toggle auto-copy off and mask on");
        tx.send(OtpClipboardWork::IncomingOtp {
            item_id: otp_when_hud_dismissed.id,
            origin_device_name: "Pixel".into(),
            allow_auto_copy: true,
        })
        .expect("enqueue hud-dismissed item while enabled");
        tx.send(OtpClipboardWork::IncomingOtp {
            item_id: otp_when_auto_copy_toggled.id,
            origin_device_name: "Pixel".into(),
            allow_auto_copy: true,
        })
        .expect("enqueue auto-copy-off item");

        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if lock_unpoisoned(&outcomes).len() >= 7 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("worker drained items 6 and 7");

        assert_eq!(
            lock_unpoisoned(&outcomes)[5],
            IncomingOtpWorkOutcome::SkippedIneligible,
            "HUD-dismissed OTP must be skipped even when OTP is enabled"
        );
        assert_eq!(
            lock_unpoisoned(&outcomes)[6],
            IncomingOtpWorkOutcome::Delivered {
                item_id: otp_when_auto_copy_toggled.id,
                auto_copied: false,
                mask_by_default: true,
            }
        );
        assert!(
            !lock_unpoisoned(&copied_ids).contains(&otp_when_auto_copy_toggled.id),
            "live auto_copy_incoming=false must prevent clipboard write"
        );

        // Hold `paste_lock` (simulating concurrent slow paste), enqueue `otp_blocked_on_paste_lock`,
        // then burn it BEFORE releasing `paste_lock`: worker must re-check eligibility AFTER
        // acquiring `paste_lock` and skip both copying and announcing!
        engine
            .set_otp_config(OtpConfig {
                enabled: true,
                auto_copy_incoming: true,
                mask_by_default: false,
                ..Default::default()
            })
            .expect("re-enable auto-copy");
        let held_paste = paste_lock.lock().await;
        tx.send(OtpClipboardWork::IncomingOtp {
            item_id: otp_blocked_on_paste_lock.id,
            origin_device_name: "Pixel".into(),
            allow_auto_copy: true,
        })
        .expect("enqueue paste-lock-blocked item");
        tokio::task::yield_now().await;
        assert!(engine
            .consume_otp(otp_blocked_on_paste_lock.id, true)
            .await
            .expect("burn item while paste_lock held"));
        drop(held_paste);

        // Mid-`copy_to_clipboard` invalidation (HUD-dismissed during copy) -> MUST skip `emit_arrival`!
        tx.send(OtpClipboardWork::IncomingOtp {
            item_id: otp_invalidated_mid_copy.id,
            origin_device_name: "Pixel".into(),
            allow_auto_copy: true,
        })
        .expect("enqueue mid-copy invalidation item");
        tokio::time::timeout(Duration::from_secs(3), mid_copy_started.notified())
            .await
            .expect("mid-copy item started copying");
        lock_unpoisoned(&hud_dismissed).insert(otp_invalidated_mid_copy.id);
        release_mid_copy.notify_one();

        // Mid-`copy_to_clipboard` `mask_by_default` toggle -> MUST emit fresh `mask_by_default = true`!
        tx.send(OtpClipboardWork::IncomingOtp {
            item_id: otp_mask_toggled_mid_copy.id,
            origin_device_name: "Pixel".into(),
            allow_auto_copy: true,
        })
        .expect("enqueue mid-copy mask toggle item");
        tokio::time::timeout(Duration::from_secs(3), mask_copy_started.notified())
            .await
            .expect("mask-toggle item started copying");
        engine
            .set_otp_config(OtpConfig {
                enabled: true,
                auto_copy_incoming: true,
                mask_by_default: true,
                ..Default::default()
            })
            .expect("toggle mask_by_default mid-copy");
        release_mask_copy.notify_one();

        drop(tx);
        worker.await.expect("worker exited cleanly");

        let outs = lock_unpoisoned(&outcomes);
        assert_eq!(outs[7], IncomingOtpWorkOutcome::SkippedIneligible);
        assert!(
            !lock_unpoisoned(&copied_ids).contains(&otp_blocked_on_paste_lock.id),
            "burned OTP blocked on paste_lock must never copy after lock release"
        );
        assert_eq!(
            outs[8],
            IncomingOtpWorkOutcome::SkippedIneligible,
            "HUD-dismissal mid-copy must suppress emit_arrival"
        );
        assert_eq!(
            outs[9],
            IncomingOtpWorkOutcome::Delivered {
                item_id: otp_mask_toggled_mid_copy.id,
                auto_copied: true,
                mask_by_default: true,
            },
            "toggling mask_by_default mid-copy must emit the fresh mask_by_default value"
        );
        let emitted_list = lock_unpoisoned(&emitted);
        assert_eq!(
            emitted_list.len(),
            2,
            "only auto-copy-off item and mid-copy mask-toggled item should emit otp-arrival"
        );
        assert_eq!(emitted_list[0].item.id, otp_when_auto_copy_toggled.id.to_string());
        assert_eq!(emitted_list[1].item.id, otp_mask_toggled_mid_copy.id.to_string());
        assert!(emitted_list[1].mask_by_default);

        engine.shutdown();
    }

    #[tokio::test]
    async fn clear_tracked_otp_clipboard_serializes_under_paste_lock_before_draining_tracked_ids() {
        let (_dir, engine) = test_engine("OTP-Clear-Lock-Order", PlatformKind::Windows).await;
        let paste_lock = Arc::new(tokio::sync::Mutex::new(()));
        let tracked = Arc::new(Mutex::new(otp_bridge::TrackedClipboardOtps::default()));
        let paste_grace = Arc::new(Mutex::new(HashMap::<Uuid, Instant>::new()));
        let cleared = Arc::new(Mutex::new(Vec::<Vec<String>>::new()));
        let item_id = Uuid::now_v7();

        // Simulate an in-flight `write_ephemeral_otp_clipboard` holding `paste_lock` before it
        // finishes calling `tracked.track(item_id, ...)`.
        let held_write = paste_lock.lock().await;
        let clear_task = {
            let eng = Arc::clone(&engine);
            let pl = Arc::clone(&paste_lock);
            let tr = Arc::clone(&tracked);
            let pg = Arc::clone(&paste_grace);
            let cl = Arc::clone(&cleared);
            tokio::spawn(async move {
                clear_tracked_otp_clipboard_with(
                    &eng,
                    &pl,
                    &tr,
                    &pg,
                    item_id,
                    Vec::new(),
                    move |codes| async move {
                        lock_unpoisoned(&cl).push(codes);
                    },
                )
                .await;
            })
        };

        // Yield so `clear_task` blocks on `paste_lock` rather than draining early.
        tokio::task::yield_now().await;
        lock_unpoisoned(&tracked).track(item_id, "123 456", "123456");
        drop(held_write);

        clear_task.await.expect("clear task finished");
        assert!(
            lock_unpoisoned(&tracked).tracked_ids().is_empty(),
            "tracked entry inserted by in-flight write must be drained cleanly with zero orphans"
        );
        assert_eq!(
            *lock_unpoisoned(&cleared),
            vec![vec!["123 456".to_string(), "123456".to_string()]],
            "clear_codes must receive the tracked codes written right before paste_lock released"
        );

        // When `auto_clear_clipboard_on_expiry == false`, still serialize under `paste_lock` and
        // drain `tracked_clipboard_otps` without invoking OS clipboard clear.
        engine
            .set_otp_config(OtpConfig {
                auto_clear_clipboard_on_expiry: false,
                ..Default::default()
            })
            .expect("disable auto_clear_clipboard_on_expiry");
        let item_id_2 = Uuid::now_v7();
        let held_write_2 = paste_lock.lock().await;
        let clear_task_2 = {
            let eng = Arc::clone(&engine);
            let pl = Arc::clone(&paste_lock);
            let tr = Arc::clone(&tracked);
            let pg = Arc::clone(&paste_grace);
            let cl = Arc::clone(&cleared);
            tokio::spawn(async move {
                clear_tracked_otp_clipboard_with(
                    &eng,
                    &pl,
                    &tr,
                    &pg,
                    item_id_2,
                    vec!["999888".into()],
                    move |codes| async move {
                        lock_unpoisoned(&cl).push(codes);
                    },
                )
                .await;
            })
        };
        tokio::task::yield_now().await;
        lock_unpoisoned(&tracked).track(item_id_2, "999888", "999888");
        drop(held_write_2);

        clear_task_2.await.expect("clear task 2 finished");
        assert!(
            lock_unpoisoned(&tracked).tracked_ids().is_empty(),
            "disabled auto-clear must still drain tracked_clipboard_otps cleanly"
        );
        assert_eq!(
            lock_unpoisoned(&cleared).len(),
            1,
            "disabled auto-clear must not clear the OS clipboard"
        );

        engine.shutdown();
    }

    #[tokio::test]
    async fn ambient_hud_sync_preserves_paste_stack_team_offers_and_secondary_otps_on_paste_disable_and_hide_pill() {
        use unisync_core::{
            CreateTeamCircleParams, TeamDispatchPlan, TeamDispatchRoute,
        };

        // 1. Spin up paired sender & receiver engines so receiver holds a REAL pending Team Arrival Blade.
        let sender_dir = tempfile::tempdir().expect("sender dir");
        let receiver_dir = tempfile::tempdir().expect("receiver dir");

        let mut sender_cfg = EngineConfig::default_for(
            sender_dir.path().to_path_buf(),
            "Sender Mac".into(),
            PlatformKind::MacOs,
        );
        sender_cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        sender_cfg.enable_mdns = false;
        sender_cfg.enable_iroh = false;
        sender_cfg.url_previews_enabled = false;
        let sender = UniSyncEngine::start(sender_cfg).await.expect("start sender");

        let mut receiver_cfg = EngineConfig::default_for(
            receiver_dir.path().to_path_buf(),
            "Receiver PC".into(),
            PlatformKind::Windows,
        );
        receiver_cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        receiver_cfg.enable_mdns = false;
        receiver_cfg.enable_iroh = false;
        receiver_cfg.url_previews_enabled = false;
        let receiver = UniSyncEngine::start(receiver_cfg)
            .await
            .expect("start receiver");

        let circle = sender
            .create_team_circle(CreateTeamCircleParams {
                name: "Launch Squad".into(),
                ..Default::default()
            })
            .expect("create circle");
        receiver
            .join_team_circle_room_code(
                circle.team_circle_id,
                sender.local_quic_addr(),
                &circle.room_code.expect("room code"),
            )
            .await
            .expect("join circle");

        let circles = sender.list_team_circles().expect("list circles");
        let joined = circles
            .iter()
            .find(|c| c.team_circle_id == circle.team_circle_id)
            .expect("joined circle");
        let recipient_user_id = joined
            .members
            .iter()
            .find(|m| !m.is_self && m.devices.iter().any(|d| d.device_id == receiver.device_id()))
            .map(|m| m.user_id)
            .expect("recipient user id");

        let clip = sender
            .capture_manual_text(
                "Deployment checklist".into(),
                None,
                None,
                &ClipboardProbe::default(),
            )
            .await
            .expect("capture clip")
            .expect("clip stored");
        let _ = sender
            .set_clip_space(clip.id, SpaceId::Work)
            .await
            .expect("set work space");
        let fresh = sender
            .storage()
            .get_item(clip.id)
            .expect("reload clip")
            .expect("clip exists");
        let sp = sender.get_item_space_info(clip.id).expect("space info");
        let rv = UniSyncEngine::team_clip_review_version(&fresh, sp.space_id);
        let mut versions = HashMap::new();
        versions.insert(clip.id, rv);
        let _ = sender
            .dispatch_reviewed_team_batch(
                TeamDispatchPlan {
                    team_circle_id: circle.team_circle_id,
                    ttl_secs: 300,
                    routes: vec![TeamDispatchRoute {
                        recipient_user_id,
                        recipient_device_ids: vec![receiver.device_id()],
                        item_ids: vec![clip.id],
                        note: Some("Needs approval".into()),
                        overridden_secret_item_ids: Vec::new(),
                    }],
                },
                versions,
                SpaceId::Work,
            )
            .await
            .expect("dispatch team offer");

        let offer_dispatch_id = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Some(offer) = receiver.list_pending_team_offers().first() {
                    break offer.dispatch_id;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("receiver got pending team offer");

        // 2. Arm Paste Stack on receiver AND capture TWO active OTPs (`otp_1`, `otp_2`).
        let overlays = overlay_windows::OverlayRuntimeState::new();
        let dismissed = Mutex::new(HashSet::new());
        overlays.with_paste_stack(|stack| stack.arm(paste_stack::now_unix_ms()));

        let otp_1 = receiver
            .capture_otp(OtpCaptureInput {
                raw_text: "Your GitHub verification code is 111222".into(),
                title: Some("GitHub".into()),
                sender: Some("GitHub".into()),
                app_id: Some("com.apple.MobileSMS".into()),
                app_name: Some("Messages".into()),
                channel: unisync_protocol::OtpChannel::Sms,
                received_at_ms: 0,
            })
            .await
            .expect("capture otp 1")
            .expect("otp 1 stored");
        let otp_2 = receiver
            .capture_otp(OtpCaptureInput {
                raw_text: "Your Stripe verification code is 333444".into(),
                title: Some("Stripe".into()),
                sender: Some("Stripe".into()),
                app_id: Some("com.apple.MobileSMS".into()),
                app_name: Some("Messages".into()),
                channel: unisync_protocol::OtpChannel::Sms,
                received_at_ms: 0,
            })
            .await
            .expect("capture otp 2")
            .expect("otp 2 stored");

        let hud_before = build_ambient_hud_state_for_engine(&receiver, &overlays, &dismissed);
        assert_eq!(hud_before.active_otps.len(), 2);
        assert!(hud_before.paste_stack.armed);
        assert_eq!(hud_before.pending_team_offers.len(), 1);
        assert!(hud_before.has_visible_content());

        // 3. B1 Contract (paste_otp_item): consuming `otp_1` (even without burn) must remove ONLY
        //    `otp_1` while keeping secondary `otp_2`, armed Paste Stack, and Team Arrival Blade visible!
        assert!(receiver.consume_otp(otp_1.id, false).await.expect("consume otp 1"));
        let hud_after_paste = build_ambient_hud_state_for_engine(&receiver, &overlays, &dismissed);
        let remaining_otp_ids: Vec<&str> = hud_after_paste
            .active_otps
            .iter()
            .filter_map(|v| v.get("id").and_then(|id| id.as_str()))
            .collect();
        assert_eq!(remaining_otp_ids, vec![otp_2.id.to_string()]);
        assert!(hud_after_paste.paste_stack.armed);
        assert_eq!(hud_after_paste.pending_team_offers.len(), 1);
        assert!(
            hud_after_paste.has_visible_content(),
            "pasting one OTP must NOT wipe secondary OTP, Paste Stack, or Team Arrival Blade"
        );
        assert_eq!(
            event_pump::TrayAttentionSnapshot::collect(&receiver).active_otp_count,
            1
        );

        // 4. B1 Contract (hide_otp_pill): HUD-dismissing the visible OTP removes ONLY the OTP
        //    satellite while keeping Paste Stack & Team Arrival Blade visible, AND `list_active_otps`
        //    (`collect_visible_active_otps(..., Some(&dismissed))`) stays empty so `unisync://changed`
        //    never resurrects HUD-dismissed OTPs; a brand-new OTP still appears!
        assert_eq!(
            dismiss_otp_from_hud(&receiver, &dismissed, None),
            Some(otp_2.id)
        );
        let hud_after_hide_pill =
            build_ambient_hud_state_for_engine(&receiver, &overlays, &dismissed);
        assert!(hud_after_hide_pill.active_otps.is_empty());
        assert!(
            collect_visible_active_otps(&receiver, Some(&dismissed)).is_empty(),
            "list_active_otps backing query must not resurrect HUD-dismissed OTPs on unisync://changed"
        );
        assert!(hud_after_hide_pill.paste_stack.armed);
        assert_eq!(hud_after_hide_pill.pending_team_offers.len(), 1);
        assert!(hud_after_hide_pill.has_visible_content());

        let otp_3 = receiver
            .capture_otp(OtpCaptureInput {
                raw_text: "Your AWS verification code is 555666".into(),
                title: Some("AWS".into()),
                sender: Some("AWS".into()),
                app_id: Some("com.apple.MobileSMS".into()),
                app_name: Some("Messages".into()),
                channel: unisync_protocol::OtpChannel::Sms,
                received_at_ms: 0,
            })
            .await
            .expect("capture otp 3")
            .expect("otp 3 stored");
        let hud_after_new_otp =
            build_ambient_hud_state_for_engine(&receiver, &overlays, &dismissed);
        let new_otp_ids: Vec<&str> = hud_after_new_otp
            .active_otps
            .iter()
            .filter_map(|v| v.get("id").and_then(|id| id.as_str()))
            .collect();
        assert_eq!(new_otp_ids, vec![otp_3.id.to_string()]);

        // 5. B1 Contract (set_otp_config enabled=false): disabling OTP clears `active_otps` and
        //    tray OTP badge while keeping armed Paste Stack and Team Arrival Blade visible!
        receiver
            .set_otp_config(OtpConfig {
                enabled: false,
                ..Default::default()
            })
            .expect("disable otp");
        let hud_after_disable =
            build_ambient_hud_state_for_engine(&receiver, &overlays, &dismissed);
        assert!(hud_after_disable.active_otps.is_empty());
        assert!(hud_after_disable.paste_stack.armed);
        assert_eq!(hud_after_disable.pending_team_offers.len(), 1);
        assert!(
            hud_after_disable.has_visible_content(),
            "disabling OTP must NOT wipe Paste Stack or Team Arrival Blades"
        );
        let tray_after_disable = event_pump::TrayAttentionSnapshot::collect(&receiver);
        assert_eq!(tray_after_disable.active_otp_count, 0);
        assert_eq!(tray_after_disable.pending_team_offers, 1);

        // 6. Once Paste Stack is disarmed AND Team offer is declined, `has_visible_content()`
        //    becomes `false` so `update_ambient_hud` hides `ambient-hud` cleanly!
        overlays.with_paste_stack(|stack| stack.clear());
        receiver
            .respond_team_offer(
                offer_dispatch_id,
                unisync_core::TeamOfferAction::Decline,
                None,
                false,
            )
            .await
            .expect("decline team offer");
        let hud_empty = build_ambient_hud_state_for_engine(&receiver, &overlays, &dismissed);
        assert!(!hud_empty.has_visible_content());

        sender.shutdown();
        receiver.shutdown();
    }

    #[tokio::test]
    async fn hide_otp_pill_dismisses_single_card_and_saving_enabled_otp_config_preserves_active_dismissals() {
        let (_dir, engine) = test_engine("OTP-H4-Single-Dismiss", PlatformKind::Windows).await;
        let overlays = overlay_windows::OverlayRuntimeState::new();
        let dismissed = Mutex::new(HashSet::<Uuid>::new());

        let otp_1 = engine
            .capture_otp(OtpCaptureInput {
                raw_text: "Your GitHub verification code is 111222".into(),
                title: Some("GitHub".into()),
                sender: Some("GitHub".into()),
                app_id: Some("com.apple.MobileSMS".into()),
                app_name: Some("Messages".into()),
                channel: unisync_protocol::OtpChannel::Sms,
                received_at_ms: 0,
            })
            .await
            .expect("capture otp 1")
            .expect("otp 1 stored");
        // Small sleep so otp_2 has strictly newer HLC timestamp and appears on top.
        tokio::time::sleep(Duration::from_millis(5)).await;
        let otp_2 = engine
            .capture_otp(OtpCaptureInput {
                raw_text: "Your Stripe verification code is 333444".into(),
                title: Some("Stripe".into()),
                sender: Some("Stripe".into()),
                app_id: Some("com.apple.MobileSMS".into()),
                app_name: Some("Messages".into()),
                channel: unisync_protocol::OtpChannel::Sms,
                received_at_ms: 0,
            })
            .await
            .expect("capture otp 2")
            .expect("otp 2 stored");

        // (a) 2 active OTPs -> hide_otp_pill(Some(otp_1.id)) dismisses ONLY otp_1, keeping otp_2 visible.
        assert_eq!(
            dismiss_otp_from_hud(&engine, &dismissed, Some(otp_1.id)),
            Some(otp_1.id)
        );
        let visible_a: Vec<Uuid> = collect_visible_active_otps(&engine, Some(&dismissed))
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(
            visible_a,
            vec![otp_2.id],
            "closing otp_1 by ID must keep otp_2 visible"
        );
        let hud_a = build_ambient_hud_state_for_engine(&engine, &overlays, &dismissed);
        assert_eq!(hud_a.active_otps.len(), 1);
        assert!(hud_a.has_visible_content());

        // (b) Reset dismissals -> hide_otp_pill(None) dismisses ONLY the top/primary OTP (otp_2),
        //     keeping the secondary OTP (otp_1) visible.
        lock_unpoisoned(&dismissed).clear();
        let initial_order: Vec<Uuid> = collect_visible_active_otps(&engine, Some(&dismissed))
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(initial_order.len(), 2);
        let top_id = initial_order[0];
        let secondary_id = initial_order[1];
        assert_eq!(dismiss_otp_from_hud(&engine, &dismissed, None), Some(top_id));
        let visible_b: Vec<Uuid> = collect_visible_active_otps(&engine, Some(&dismissed))
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(
            visible_b,
            vec![secondary_id],
            "hide_otp_pill(None) must dismiss ONLY the single top active OTP"
        );

        // (c) Saving enabled OtpConfig (e.g. toggling mask_by_default) MUST preserve
        //     hud_dismissed_otp_ids for still-active OTPs so top_id does NOT pop back up!
        let stale_expired_id = Uuid::now_v7();
        lock_unpoisoned(&dismissed).insert(stale_expired_id);
        let updated_cfg = engine
            .set_otp_config(OtpConfig {
                enabled: true,
                mask_by_default: true,
                ..Default::default()
            })
            .expect("save enabled otp config");
        reconcile_hud_dismissed_otps_after_config_update(&engine, &dismissed, &updated_cfg);

        {
            let d = lock_unpoisoned(&dismissed);
            assert!(
                d.contains(&top_id),
                "saving enabled OTP config must preserve dismissed still-active OTP IDs"
            );
            assert!(
                !d.contains(&stale_expired_id),
                "expired/non-active dismissed OTP IDs must be pruned cleanly"
            );
        }
        let visible_c: Vec<Uuid> = collect_visible_active_otps(&engine, Some(&dismissed))
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(
            visible_c,
            vec![secondary_id],
            "previously dismissed top OTP must stay suppressed after saving enabled OTP config"
        );

        // (d) Once top_id is burned/consumed, pruning removes it cleanly from hud_dismissed_otp_ids.
        assert!(engine.consume_otp(top_id, true).await.expect("burn top_id"));
        reconcile_hud_dismissed_otps_after_config_update(&engine, &dismissed, &updated_cfg);
        assert!(
            lock_unpoisoned(&dismissed).is_empty(),
            "burned/expired dismissed OTP ID must be pruned once no longer active"
        );

        engine.shutdown();
    }

    #[tokio::test]
    async fn dismissed_otp_survives_a_full_hud_page_and_settings_save() {
        let (_dir, engine) = test_engine("OTP-H4-Page", PlatformKind::Windows).await;
        let dismissed = Mutex::new(HashSet::new());
        // Use distinct codes so cross-source OTP deduplication cannot merge the rows.
        let capture = |code: u32| {
            engine.capture_otp(OtpCaptureInput {
                raw_text: format!("Your GitHub verification code is {code}"),
                title: Some("GitHub".into()),
                sender: Some("GitHub".into()),
                app_id: None,
                app_name: None,
                channel: unisync_protocol::OtpChannel::Sms,
                received_at_ms: 0,
            })
        };
        let first = capture(120456).await.unwrap().unwrap();
        assert!(engine.set_pinned(first.id, true).await.unwrap());
        assert_eq!(
            dismiss_otp_from_hud(&engine, &dismissed, None),
            Some(first.id)
        );
        for i in 1..=100 {
            capture(120456 + i).await.unwrap().unwrap();
        }
        let page = collect_visible_active_otps(&engine, Some(&dismissed));
        assert_eq!(page.len(), 100);
        let newer = &page[0];
        assert!(page.iter().all(|rec| rec.id != first.id));
        // Pinning a code before newer arrivals must not reorder the HUD.
        let independent_dismissals = Mutex::new(HashSet::new());
        assert_eq!(collect_visible_active_otps(&engine, None)[0].id, newer.id);
        assert_eq!(
            dismiss_otp_from_hud(&engine, &independent_dismissals, None),
            Some(newer.id)
        );
        // Make the first page entirely ineligible. The oldest active OTP
        // must still be visible and be the default dismissal target.
        let hidden_page = Mutex::new(page.iter().map(|r| r.id).collect::<HashSet<_>>());
        let remaining = collect_visible_active_otps(&engine, Some(&hidden_page));
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, first.id);
        assert_eq!(
            dismiss_otp_from_hud(&engine, &hidden_page, None),
            Some(first.id)
        );
        assert!(collect_visible_active_otps(&engine, Some(&hidden_page)).is_empty());
        assert_eq!(collect_visible_active_otps(&engine, None).len(), 100);
        let snapshot = event_pump::LiveReconciliationSnapshot::capture(
            &engine,
            HashSet::from([first.id]),
            HashSet::new(),
        );
        assert!(
            snapshot.inactive_otp_ids.is_empty(),
            "a tracked code on row 101 is still active"
        );
        assert_eq!(snapshot.active_otps.len(), 101);
        // The HUD omitted the first record. Simulate its dropped incoming
        // broadcast and verify the 100 newer local captures cannot hide it.
        let mut snapshot = snapshot;
        let (remote, _) = snapshot
            .active_otps
            .iter_mut()
            .find(|(r, _)| r.id == first.id)
            .unwrap();
        remote.origin_device_id = unisync_protocol::DeviceId([77; 16]);
        let replay = event_pump::EventPumpTracker::new().reconcile_from_snapshot(1, snapshot);
        assert_eq!(replay.auto_copy_otp_id, Some(first.id));
        assert_eq!(replay.newly_arrived_otps.len(), 1);
        reconcile_hud_dismissed_otps_after_config_update(&engine, &dismissed, &engine.otp_config());
        assert_eq!(
            dismiss_otp_from_hud(&engine, &dismissed, Some(newer.id)),
            Some(newer.id)
        );
        assert!(engine.consume_otp(newer.id, true).await.unwrap());
        assert!(engine
            .list_active_otps()
            .unwrap()
            .iter()
            .any(|r| r.id == first.id));
        let visible = collect_visible_active_otps(&engine, Some(&dismissed));
        assert_eq!(visible.len(), 99);
        assert!(visible.iter().all(|r| r.id != first.id));
        assert!(lock_unpoisoned(&dismissed).contains(&first.id));
        engine.shutdown();
    }

    #[tokio::test]
    async fn manual_copy_and_paste_otp_never_write_stale_code_after_concurrent_burn_consume_or_expiry() {
        let (_dir, engine) = test_engine("OTP-H5-Manual-Lock", PlatformKind::Windows).await;
        let overlays = Arc::new(overlay_windows::OverlayRuntimeState::new());
        let paste_lock = Arc::new(tokio::sync::Mutex::new(()));
        let paste_grace = Arc::new(Mutex::new(HashMap::<Uuid, Instant>::new()));

        let capture_code = |code: &'static str| {
            let eng = Arc::clone(&engine);
            async move {
                eng.capture_otp(OtpCaptureInput {
                    raw_text: format!("Your Linear verification code is {code}"),
                    title: Some("Linear".into()),
                    sender: Some("Linear".into()),
                    app_id: Some("com.apple.MobileSMS".into()),
                    app_name: Some("Messages".into()),
                    channel: unisync_protocol::OtpChannel::Sms,
                    received_at_ms: 0,
                })
                .await
                .expect("capture otp")
                .expect("otp stored")
            }
        };

        engine
            .set_otp_config(OtpConfig {
                burn_after_paste: false,
                ..engine.otp_config()
            })
            .unwrap();
        let otp_burned = capture_code("200001").await;
        let otp_consumed = capture_code("200002").await;
        let otp_dismissed = capture_code("200003").await;
        let otp_still_live = capture_code("200004").await;

        let written_ids = Arc::new(Mutex::new(Vec::<Uuid>::new()));
        let pasted_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));

        // Hold `paste_lock` while manual copy & paste commands are queued waiting for it.
        let held_lock = paste_lock.lock().await;

        let copy_burned_task = {
            let eng = Arc::clone(&engine);
            let ov = Arc::clone(&overlays);
            let pl = Arc::clone(&paste_lock);
            let wr = Arc::clone(&written_ids);
            let id = otp_burned.id;
            tokio::spawn(async move {
                copy_otp_item_with(&eng, &ov, &pl, id, move |rec| async move {
                    lock_unpoisoned(&wr).push(rec.id);
                    Ok("200001".to_string())
                })
                .await
            })
        };

        let paste_consumed_task = {
            let eng = Arc::clone(&engine);
            let ov = Arc::clone(&overlays);
            let pl = Arc::clone(&paste_lock);
            let pg = Arc::clone(&paste_grace);
            let wr = Arc::clone(&written_ids);
            let pc = Arc::clone(&pasted_count);
            let id = otp_consumed.id;
            tokio::spawn(async move {
                execute_paste_otp_critical_section(
                    &eng,
                    &ov,
                    &pl,
                    &pg,
                    OTP_PASTE_GRACE_PERIOD,
                    id,
                    move |rec| async move {
                        lock_unpoisoned(&wr).push(rec.id);
                        Ok("200002".to_string())
                    },
                    move || async move {
                        pc.fetch_add(1, Ordering::SeqCst);
                        Ok(())
                    },
                )
                .await
            })
        };

        let copy_dismissed_task = {
            let eng = Arc::clone(&engine);
            let ov = Arc::clone(&overlays);
            let pl = Arc::clone(&paste_lock);
            let wr = Arc::clone(&written_ids);
            let id = otp_dismissed.id;
            tokio::spawn(async move {
                copy_otp_item_with(&eng, &ov, &pl, id, move |rec| async move {
                    lock_unpoisoned(&wr).push(rec.id);
                    Ok("200003".to_string())
                })
                .await
            })
        };

        // Yield so all three manual tasks are parked awaiting `paste_lock`.
        tokio::task::yield_now().await;

        // Concurrently burn, consume, and dismiss the three OTPs BEFORE releasing `paste_lock`.
        assert!(engine.consume_otp(otp_burned.id, true).await.expect("burn"));
        assert!(engine
            .consume_otp(otp_consumed.id, false)
            .await
            .expect("consume"));
        assert!(engine
            .dismiss_otp(otp_dismissed.id, false)
            .await
            .expect("dismiss"));

        drop(held_lock);

        assert!(
            copy_burned_task.await.expect("join").is_err(),
            "manual copy must abort when OTP was burned while waiting on paste_lock"
        );
        assert!(
            paste_consumed_task.await.expect("join").is_err(),
            "manual paste must abort when OTP was consumed while waiting on paste_lock"
        );
        assert!(
            copy_dismissed_task.await.expect("join").is_err(),
            "manual copy must abort when OTP was dismissed while waiting on paste_lock"
        );
        assert!(
            lock_unpoisoned(&written_ids).is_empty(),
            "zero stale OTPs may be written to the OS clipboard"
        );
        assert_eq!(pasted_count.load(Ordering::SeqCst), 0);

        assert!(
            !engine
                .storage()
                .get_item(otp_consumed.id)
                .unwrap()
                .unwrap()
                .is_deleted
        );
        for id in [otp_burned.id, otp_consumed.id] {
            assert!(load_paste_candidate(&engine, id).unwrap().is_none());
        }
        assert!(load_stack_candidate(&engine, otp_dismissed.id, true)
            .unwrap()
            .is_none());
        assert!(load_stack_candidate(&engine, otp_dismissed.id, false)
            .unwrap()
            .is_some());
        assert!(load_stack_candidate(&engine, otp_still_live.id, true)
            .unwrap()
            .is_some());

        // Positive control: a still-active unconsumed OTP copies cleanly under `paste_lock`.
        let wr_ok = Arc::clone(&written_ids);
        let copied = copy_otp_item_with(
            &engine,
            &overlays,
            &paste_lock,
            otp_still_live.id,
            move |rec| async move {
                lock_unpoisoned(&wr_ok).push(rec.id);
                Ok("200004".to_string())
            },
        )
        .await
        .expect("live OTP must copy cleanly");
        assert_eq!(copied, "200004");
        assert_eq!(*lock_unpoisoned(&written_ids), vec![otp_still_live.id]);

        engine.shutdown();
    }

    #[tokio::test]
    async fn immediate_burn_or_delete_during_paste_grace_defers_clipboard_clear_until_after_grace_period() {
        verify_immediate_delete_after_paste(false).await;
    }

    #[tokio::test]
    async fn paste_next_defers_immediate_delete_and_writes_only_the_normalized_code() {
        verify_immediate_delete_after_paste(true).await;
    }

    async fn verify_immediate_delete_after_paste(paste_next: bool) {
        let (_dir, engine) = test_engine("OTP-M4-Paste-Grace", PlatformKind::Windows).await;
        engine
            .set_otp_config(OtpConfig {
                enabled: true,
                burn_after_paste: true,
                auto_clear_clipboard_on_expiry: true,
                ..Default::default()
            })
            .expect("enable burn_after_paste");

        let overlays = overlay_windows::OverlayRuntimeState::new();
        let paste_lock = Arc::new(tokio::sync::Mutex::new(()));
        let tracked = Arc::new(Mutex::new(otp_bridge::TrackedClipboardOtps::default()));
        let paste_grace = Arc::new(Mutex::new(HashMap::<Uuid, Instant>::new()));

        let otp = engine
            .capture_otp(OtpCaptureInput {
                raw_text: "Your GitHub verification code is 778899".into(),
                title: Some("GitHub".into()),
                sender: Some("GitHub".into()),
                app_id: Some("com.apple.MobileSMS".into()),
                app_name: Some("Messages".into()),
                channel: unisync_protocol::OtpChannel::Sms,
                received_at_ms: 0,
            })
            .await
            .expect("capture otp")
            .expect("otp stored");

        // 1. Execute paste critical section: writes + tracks OTP, simulates Ctrl+V, and records
        //    the 350ms paste grace deadline BEFORE releasing `paste_lock`.
        let tr_write = Arc::clone(&tracked);
        let sent_at = std::sync::OnceLock::new();
        let simulate_paste = || async {
            sent_at.set(Instant::now()).unwrap();
            Ok(())
        };
        let fallback_codes = if paste_next {
            let guard = paste_lock.lock().await;
            let mut rec = load_stack_candidate(&engine, otp.id, true)
                .unwrap()
                .unwrap();
            // Clipboard captures can contain surrounding text, unlike Messages captures.
            rec.representations = plain_clipboard_record(
                engine.device_id(),
                "Your GitHub verification code is 778-899".into(),
            )
            .representations;
            rec.otp_info.as_mut().unwrap().code = "778-899".into();
            let (display, normalized) = otp_clipboard_codes(&rec).unwrap();
            let payload = plain_clipboard_record(engine.device_id(), normalized.clone());
            assert_eq!(payload.plain_text_preview().as_deref(), Some("778899"));
            assert_eq!(payload.representations.len(), 1);
            lock_unpoisoned(&tr_write).track(rec.id, &display, &normalized);
            send_otp_paste_with_grace(
                &guard,
                &paste_grace,
                OTP_PASTE_GRACE_PERIOD,
                rec.id,
                simulate_paste(),
            )
            .await
            .unwrap();
            assert!(consume_pasted_otp(&engine, &guard, rec.id).await.unwrap());
            vec![display, normalized]
        } else {
            execute_paste_otp_critical_section(
                &engine,
                &overlays,
                &paste_lock,
                &paste_grace,
                OTP_PASTE_GRACE_PERIOD,
                otp.id,
                move |rec| async move {
                    lock_unpoisoned(&tr_write).track(rec.id, "778899", "778899");
                    Ok("778899".to_string())
                },
                simulate_paste,
            )
            .await
            .expect("paste critical section succeeded")
            .0
        };
        // The clock starts at the keystroke. Consuming the OTP under the lock
        // can take an arbitrary part of that interval on a slow storage device.
        let deadline = lock_unpoisoned(&paste_grace)[&otp.id];
        assert!(deadline >= sent_at.into_inner().unwrap() + Duration::from_millis(350));

        // The next manual paste must already see the burn when the lock is released.
        {
            let _next = paste_lock.lock().await;
            assert!(load_live_manual_otp_record(&engine, otp.id).is_err());
        }
        // Poll the deletion once before checking the lock. If consumption
        // already outlasted the deadline, an immediate clear is valid too.
        let cleared_at = std::sync::OnceLock::new();
        let clear = clear_tracked_otp_clipboard_with(
            &engine,
            &paste_lock,
            &tracked,
            &paste_grace,
            otp.id,
            fallback_codes,
            |codes| async { cleared_at.set((Instant::now(), codes)).unwrap() },
        );
        tokio::pin!(clear);
        tokio::select! {
            biased;
            () = &mut clear => {}
            () = std::future::ready(()) => {
                assert!(cleared_at.get().is_none());
                assert!(lock_unpoisoned(&tracked).tracked_ids().contains(&otp.id));
                assert!(paste_lock.try_lock().is_ok(), "grace wait held paste_lock");
                tokio::time::timeout(Duration::from_secs(3), clear)
                    .await
                    .expect("deferred clear completed cleanly");
            }
        }

        let (clear_instant, cleared_codes) = cleared_at.get().expect("clipboard cleared");
        assert!(
            *clear_instant >= deadline,
            "clipboard cleared before grace deadline"
        );
        let cleared_codes = cleared_codes.as_slice();
        if paste_next {
            assert_eq!(cleared_codes, ["778-899", "778899"]);
        } else {
            assert_eq!(cleared_codes, ["778899"]);
        }
        assert!(lock_unpoisoned(&tracked).tracked_ids().is_empty());
        assert!(remaining_otp_paste_grace(&paste_grace, otp.id).is_none());

        engine.shutdown();
    }
}
