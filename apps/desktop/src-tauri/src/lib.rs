use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use directories::{ProjectDirs, UserDirs};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, LogicalSize, Manager, State, WindowEvent};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};
use tracing::{info, warn};
use unisync_core::{
    apply_verified_update, check_sparkle_appcast, download_and_verify_update,
    pinned_sparkle_public_key, ClipboardProbe, DiscoveredPeer, EngineConfig, EngineEvent,
    PrivacyPolicyConfig, SearchFilter, TransferDirection, TransferSnapshot, TransferStatus,
    UniSyncEngine, UpdateTarget, DEFAULT_SPARKLE_FEED_URL,
};
use unisync_mcp::{load_or_create_mcp_token, spawn_http_mcp_server, McpHandler, RunningMcpHttp};
use unisync_plugins::{PluginAction, PluginError, PluginHost, PluginInput};
use unisync_protocol::{
    ColorInfo, DeviceId, PairingMode, PasteRecord, PasteType, PlatformKind, TransportTier,
};
use uuid::Uuid;

#[cfg(windows)]
use unisync_platform_windows::{
    recognize_text_from_image_bytes, set_autostart as platform_set_autostart,
    simulate_paste_ctrl_v, WindowsClipboardService,
};

#[cfg(target_os = "macos")]
use unisync_platform_macos::{
    check_native_sparkle_updates, is_native_sparkle_available, recognize_text_from_image_bytes as mac_vision_ocr,
    set_autostart as mac_set_autostart, simulate_paste_cmd_v, start_native_sparkle,
    write_record_to_pasteboard as mac_write_record,
    write_text_with_origin as mac_write_text_plain, MacosClipboardService,
};

#[cfg(target_os = "linux")]
use unisync_platform_linux::{
    set_autostart as linux_set_autostart, spawn_linux_clipboard_monitor, write_clipboard_text,
};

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

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DesktopPrefs {
    hotkey: String,
    local_only_delete: bool,
    autostart: bool,
    capture_enabled: bool,
    excluded_apps: Vec<String>,
    relay_url: Option<String>,
    relay_token: Option<String>,
    #[serde(default)]
    setup_completed: bool,
    #[serde(default)]
    device_name: Option<String>,
    #[serde(default = "default_true")]
    url_previews_enabled: bool,
    #[serde(default = "default_true")]
    incoming_sync_toasts: bool,
    #[serde(default = "default_true")]
    auto_accept_files: bool,
    #[serde(default)]
    download_dir: Option<String>,
    #[serde(default = "default_media_ttl_days")]
    media_ttl_days: u32,
    #[serde(default = "default_max_storage_mb")]
    max_storage_mb: u32,
    #[serde(default = "default_true")]
    auto_check_updates: bool,
    #[serde(default = "default_feed_url")]
    sparkle_feed_url: String,
    #[serde(default)]
    mcp_enabled: bool,
}

impl Default for DesktopPrefs {
    fn default() -> Self {
        Self {
            hotkey: if cfg!(target_os = "macos") {
                "CommandOrControl+Shift+V".to_string()
            } else {
                "Ctrl+Shift+V".to_string()
            },
            local_only_delete: false,
            autostart: false,
            capture_enabled: true,
            excluded_apps: Vec::new(),
            relay_url: None,
            relay_token: None,
            setup_completed: false,
            device_name: None,
            url_previews_enabled: true,
            incoming_sync_toasts: true,
            auto_accept_files: true,
            download_dir: None,
            media_ttl_days: default_media_ttl_days(),
            max_storage_mb: default_max_storage_mb(),
            auto_check_updates: true,
            sparkle_feed_url: default_feed_url(),
            mcp_enabled: false,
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
        return std::env::var("HOSTNAME").unwrap_or_else(|_| "UniSync Mac".to_string());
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
    if native_sparkle_active() {
        "Sparkle 2 Native (macOS)".to_string()
    } else if cfg!(target_os = "macos") {
        "Sparkle Appcast 2.0 (Ed25519 · macOS)".to_string()
    } else if cfg!(windows) {
        "Sparkle Appcast 2.0 (Ed25519 · Windows)".to_string()
    } else {
        "Sparkle Appcast 2.0 (Ed25519 · Linux)".to_string()
    }
}

// -----------------------------------------------------------------------------
// DTOs
// -----------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
struct FileEntryDto {
    relative_path: String,
    size_bytes: u64,
    is_dir: bool,
}

#[derive(Debug, Clone, Serialize)]
struct PasteItemDto {
    id: String,
    origin_device_id: String,
    origin_device_name: String,
    created_ms: u64,
    updated_ms: u64,
    primary_type: String,
    preview_text: String,
    html_content: Option<String>,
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
    thumbnail_data_url: Option<String>,
    blob_cached_locally: bool,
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
}

#[derive(Debug, Clone, Serialize)]
struct DiscoveredPeerDto {
    device_id: String,
    device_name: String,
    platform: String,
    addr: String,
    iroh_node_id: Option<String>,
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
    setup_completed: bool,
    hotkey: String,
    local_only_delete: bool,
    autostart: bool,
    url_previews_enabled: bool,
    incoming_sync_toasts: bool,
    auto_accept_files: bool,
    download_dir: String,
    media_ttl_days: u32,
    max_storage_mb: u32,
    sparkle_backend: String,
    sparkle_feed_url: String,
    auto_check_updates: bool,
    mcp_running: bool,
    mcp_addr: Option<String>,
    mcp_token: Option<String>,
    relay_url: Option<String>,
    excluded_apps: Vec<String>,
    all_tags: Vec<String>,
    peers: Vec<PeerDto>,
}

struct AppState {
    engine: Arc<UniSyncEngine>,
    data_dir: PathBuf,
    prefs: RwLock<DesktopPrefs>,
    connected_tiers: RwLock<HashMap<DeviceId, TransportTier>>,
    discovered: RwLock<HashMap<DeviceId, DiscoveredPeer>>,
    plugin_host: PluginHost,
    mcp_server: Mutex<Option<RunningMcpHttp>>,
    #[cfg(windows)]
    clipboard: Mutex<Option<WindowsClipboardService>>,
    #[cfg(target_os = "macos")]
    _mac_clipboard: Mutex<Option<MacosClipboardService>>,
}

impl AppState {
    fn save_prefs(&self) {
        let prefs = self.prefs.read().expect("prefs lock").clone();
        if let Ok(json) = serde_json::to_string_pretty(&prefs) {
            let _ = std::fs::write(self.data_dir.join("desktop_prefs.json"), json);
        }
    }

    fn effective_download_dir(&self) -> PathBuf {
        let prefs = self.prefs.read().expect("prefs lock");
        prefs
            .download_dir
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| default_download_dir(&self.data_dir))
    }

    fn peer_name_for(&self, id: DeviceId) -> String {
        self.engine
            .active_members()
            .into_iter()
            .find(|m| m.device_id == id)
            .map(|m| m.device_name)
            .unwrap_or_else(|| id.to_hex()[..8].to_string())
    }

    fn build_status_dto(&self) -> StatusDto {
        let prefs = self.prefs.read().expect("prefs lock").clone();
        let tiers = self.connected_tiers.read().expect("tiers lock").clone();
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

        let peers = self
            .engine
            .active_members()
            .into_iter()
            .map(|m| {
                let is_self = m.device_id == self_id;
                let tier = tiers.get(&m.device_id).copied();
                PeerDto {
                    device_id: m.device_id.to_hex(),
                    device_name: m.device_name,
                    platform: m.platform.display_name().to_string(),
                    is_self,
                    connected: is_self || tier.is_some(),
                    transport_tier: tier.map(|t| format!("{t:?}")),
                    iroh_node_id: m.iroh_node_id,
                    endpoints: m
                        .endpoints
                        .into_iter()
                        .map(|e| format!("{}:{}", e.ip, e.port))
                        .collect(),
                }
            })
            .collect();

        let (mcp_running, mcp_addr, mcp_token) = {
            let guard = self.mcp_server.lock().expect("mcp lock");
            match guard.as_ref() {
                Some(srv) => (
                    true,
                    Some(format!("http://{}/mcp", srv.local_addr)),
                    Some(srv.bearer_token.clone()),
                ),
                None => (false, None, None),
            }
        };

        let all_tags = self.engine.storage().list_all_tags().unwrap_or_default();
        let prof = self.engine.local_profile();
        StatusDto {
            device_id: self_id.to_hex(),
            device_name: prof.device_name,
            platform: prof.platform.display_name().to_string(),
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            circle_id,
            circle_epoch,
            quic_addr: self.engine.local_quic_addr().to_string(),
            iroh_node_id: self.engine.iroh_node_id(),
            capture_enabled: prefs.capture_enabled,
            setup_completed: prefs.setup_completed,
            hotkey: prefs.hotkey,
            local_only_delete: prefs.local_only_delete,
            autostart: prefs.autostart,
            url_previews_enabled: prefs.url_previews_enabled,
            incoming_sync_toasts: prefs.incoming_sync_toasts,
            auto_accept_files: prefs.auto_accept_files,
            download_dir: self.effective_download_dir().to_string_lossy().to_string(),
            media_ttl_days: prefs.media_ttl_days,
            max_storage_mb: prefs.max_storage_mb,
            sparkle_backend: sparkle_backend_label(),
            sparkle_feed_url: prefs.sparkle_feed_url,
            auto_check_updates: prefs.auto_check_updates,
            mcp_running,
            mcp_addr,
            mcp_token,
            relay_url: prefs.relay_url,
            excluded_apps: prefs.excluded_apps,
            all_tags,
            peers,
        }
    }

    fn record_to_dto(&self, rec: &PasteRecord) -> PasteItemDto {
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
            .find_map(|r| r.blob_ref.as_ref());

        let (file_name, file_entries, thumbnail_data_url, blob_cached_locally) = match blob_ref {
            Some(b) => {
                let thumb = b
                    .thumbnail_bytes
                    .as_ref()
                    .map(|bytes| format!("data:image/png;base64,{}", B64.encode(bytes)));
                let cached = self.engine.blob_store().has_blob(&b.blob_hash)
                    || self
                        .engine
                        .storage()
                        .find_local_ref_path(&b.blob_hash)
                        .ok()
                        .flatten()
                        .is_some();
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

        PasteItemDto {
            id: rec.id.to_string(),
            origin_device_id: rec.origin_device_id.to_hex(),
            origin_device_name: self.peer_name_for(rec.origin_device_id),
            created_ms: rec.created_hlc.physical_ms,
            updated_ms: rec.updated_hlc.physical_ms,
            primary_type: format!("{:?}", rec.primary_type),
            preview_text: rec.plain_text_preview().unwrap_or_default(),
            html_content,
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
            thumbnail_data_url,
            blob_cached_locally,
        }
    }

    fn write_to_os_clipboard(&self, rec: PasteRecord, plain_text_only: bool) {
        #[cfg(windows)]
        {
            if let Some(svc) = self.clipboard.lock().expect("clip lock").as_ref() {
                svc.write_record(rec, plain_text_only);
            }
        }
        #[cfg(target_os = "macos")]
        {
            let eng = self.engine.clone();
            if plain_text_only {
                if let Some(plain) = rec.plain_text_preview() {
                    let tag = rec.id.to_string();
                    let _ = mac_write_text_plain(&tag, Some(&plain), None, None);
                }
            } else {
                let _ = tauri::async_runtime::block_on(async move {
                    mac_write_record(&eng, &rec).await
                });
            }
        }
        #[cfg(target_os = "linux")]
        {
            let _ = plain_text_only;
            if let Some(plain) = rec.plain_text_preview() {
                let _ = write_clipboard_text(&plain);
            }
        }
    }
}

/// Shows the centered Standard App Window (UniSync always runs as a standard native desktop window).
fn show_standard_window(app: &AppHandle, reset_geometry: bool) {
    let Some(win) = app.get_webview_window("main") else {
        return;
    };
    if reset_geometry {
        let _ = win.set_size(LogicalSize::new(980.0, 700.0));
        let _ = win.center();
    }
    let _ = win.unminimize();
    let _ = win.show();
    let _ = win.set_focus();
    let _ = app.emit("unisync://picker-shown", ());
}

fn toggle_main_window(app: &AppHandle) {
    let Some(win) = app.get_webview_window("main") else {
        return;
    };
    let visible = win.is_visible().unwrap_or(false);
    let minimized = win.is_minimized().unwrap_or(false);
    if visible && !minimized {
        let _ = win.hide();
    } else {
        show_standard_window(app, false);
    }
}

fn open_in_os(path: &Path, reveal_parent: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        if reveal_parent {
            std::process::Command::new("explorer")
                .arg("/select,")
                .arg(path)
                .spawn()
                .map_err(|e| e.to_string())?;
        } else {
            std::process::Command::new("cmd")
                .args(["/C", "start", ""])
                .arg(path)
                .spawn()
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        let mut cmd = std::process::Command::new("open");
        if reveal_parent {
            cmd.arg("-R");
        }
        cmd.arg(path).spawn().map_err(|e| e.to_string())?;
        Ok(())
    }
    #[cfg(target_os = "linux")]
    {
        let target = if reveal_parent {
            path.parent().unwrap_or(path)
        } else {
            path
        };
        std::process::Command::new("xdg-open")
            .arg(target)
            .spawn()
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}

// -----------------------------------------------------------------------------
// Tauri Commands — Clipboard & History
// -----------------------------------------------------------------------------

#[tauri::command]
fn get_status(state: State<'_, Arc<AppState>>) -> StatusDto {
    state.build_status_dto()
}

#[tauri::command]
fn search_items(
    state: State<'_, Arc<AppState>>,
    query: Option<String>,
    tag: Option<String>,
    paste_type: Option<String>,
    pinned_only: bool,
    limit: u32,
    offset: u32,
) -> Result<Vec<PasteItemDto>, String> {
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
    let recs = state
        .engine
        .search(&SearchFilter {
            query,
            tag,
            paste_type: pt,
            pinned_only,
            limit,
            offset,
        })
        .map_err(|e| e.to_string())?;
    Ok(recs.iter().map(|r| state.record_to_dto(r)).collect())
}

#[tauri::command]
async fn paste_item(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    item_id: String,
    plain_text_only: bool,
    auto_paste: bool,
) -> Result<(), String> {
    let id = Uuid::parse_str(&item_id).map_err(|e| e.to_string())?;
    let rec = state
        .engine
        .storage()
        .get_item(id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "item not found".to_string())?;

    state.write_to_os_clipboard(rec, plain_text_only);

    if auto_paste {
        if let Some(win) = app.get_webview_window("main") {
            let _ = win.hide();
        }
        tokio::time::sleep(std::time::Duration::from_millis(65)).await;
        #[cfg(windows)]
        {
            let _ = simulate_paste_ctrl_v();
        }
        #[cfg(target_os = "macos")]
        {
            let _ = simulate_paste_cmd_v();
        }
    }
    Ok(())
}

#[tauri::command]
async fn paste_sequential(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    item_ids: Vec<String>,
    plain_text_only: bool,
) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.hide();
    }
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;

    for (idx, id_str) in item_ids.iter().enumerate() {
        if let Ok(id) = Uuid::parse_str(id_str) {
            if let Ok(Some(rec)) = state.engine.storage().get_item(id) {
                state.write_to_os_clipboard(rec, plain_text_only);
                tokio::time::sleep(std::time::Duration::from_millis(60)).await;
                #[cfg(windows)]
                {
                    let _ = simulate_paste_ctrl_v();
                }
                #[cfg(target_os = "macos")]
                {
                    let _ = simulate_paste_cmd_v();
                }
                if idx + 1 < item_ids.len() {
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                }
            }
        }
    }
    Ok(())
}

#[tauri::command]
async fn capture_dropped_files(
    state: State<'_, Arc<AppState>>,
    paths: Vec<String>,
) -> Result<usize, String> {
    let pb: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
    let count = pb.len();
    let probe = ClipboardProbe {
        source_app_name: Some("Drag & Drop".into()),
        ..Default::default()
    };
    state
        .engine
        .capture_local_files(pb, &probe)
        .await
        .map_err(|e| e.to_string())?;
    Ok(count)
}

#[tauri::command]
async fn delete_item(
    state: State<'_, Arc<AppState>>,
    item_id: String,
    local_only: Option<bool>,
) -> Result<bool, String> {
    let id = Uuid::parse_str(&item_id).map_err(|e| e.to_string())?;
    let local = local_only.unwrap_or_else(|| state.prefs.read().expect("prefs").local_only_delete);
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
    state
        .engine
        .edit_text(id, new_text, new_html)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn run_ocr(state: State<'_, Arc<AppState>>, item_id: String) -> Result<String, String> {
    let id = Uuid::parse_str(&item_id).map_err(|e| e.to_string())?;
    let rec = state
        .engine
        .storage()
        .get_item(id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "item not found".to_string())?;
    let bref = rec
        .representations
        .iter()
        .find_map(|r| r.blob_ref.as_ref())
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

    #[cfg(windows)]
    let text = tokio::task::spawn_blocking(move || recognize_text_from_image_bytes(&bytes))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    #[cfg(target_os = "macos")]
    let text = tokio::task::spawn_blocking(move || mac_vision_ocr(&bytes))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    #[cfg(not(any(windows, target_os = "macos")))]
    let text = {
        let _ = bytes;
        return Err("Native OCR adapter is built-in on macOS (Vision) and Windows (WinRT)".into());
    };

    if !text.is_empty() {
        let _ = state.engine.set_ocr_text(id, text.clone()).await;
    }
    Ok(text)
}

// -----------------------------------------------------------------------------
// Tauri Commands — Pairing & Device Circle
// -----------------------------------------------------------------------------

#[tauri::command]
fn start_pairing_acceptor(
    state: State<'_, Arc<AppState>>,
    mode: String,
) -> Result<PairingOfferDto, String> {
    let pm = match mode.as_str() {
        "QrSecret" => PairingMode::QrSecret,
        _ => PairingMode::Pin6,
    };
    let offer = state
        .engine
        .start_pairing_acceptor(pm, 180)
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
async fn pair_with_pin(
    state: State<'_, Arc<AppState>>,
    addr: String,
    pin: String,
) -> Result<String, String> {
    let trimmed = addr.trim();
    let fallback_iroh = {
        let map = state.discovered.read().expect("discovered lock");
        map.values()
            .find(|p| {
                p.iroh_node_id.as_deref() == Some(trimmed)
                    || p.endpoints.iter().any(|ep| {
                        ep.ip
                            .parse::<IpAddr>()
                            .ok()
                            .map(|ip| SocketAddr::new(ip, ep.port).to_string() == trimmed)
                            .unwrap_or(false)
                    })
            })
            .and_then(|p| p.iroh_node_id.clone())
    };
    let peer = state
        .engine
        .pair_with_pin_auto(trimmed, pin.trim(), fallback_iroh.as_deref())
        .await
        .map_err(|e| e.to_string())?;
    Ok(peer.device_name)
}

#[tauri::command]
async fn pair_with_qr_uri(state: State<'_, Arc<AppState>>, uri: String) -> Result<String, String> {
    let peer = state
        .engine
        .pair_with_qr_uri(&uri)
        .await
        .map_err(|e| e.to_string())?;
    Ok(peer.device_name)
}

#[tauri::command]
fn get_discovered_peers(state: State<'_, Arc<AppState>>) -> Vec<DiscoveredPeerDto> {
    state
        .discovered
        .read()
        .expect("discovered lock")
        .values()
        .filter_map(|p| {
            let formatted_addr = p
                .endpoints
                .iter()
                .find_map(|ep| {
                    ep.ip
                        .parse::<IpAddr>()
                        .ok()
                        .map(|ip| SocketAddr::new(ip, ep.port).to_string())
                })
                .or_else(|| p.iroh_node_id.clone())?;
            Some(DiscoveredPeerDto {
                device_id: p.device_id.to_hex(),
                device_name: p.device_name.clone(),
                platform: p.platform.display_name().to_string(),
                addr: formatted_addr,
                iroh_node_id: p.iroh_node_id.clone(),
            })
        })
        .collect()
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
fn list_transfers(state: State<'_, Arc<AppState>>) -> Vec<FileTransferDto> {
    state
        .engine
        .list_transfers()
        .iter()
        .map(FileTransferDto::from)
        .collect()
}

#[tauri::command]
async fn send_files(
    state: State<'_, Arc<AppState>>,
    peer_ids: Vec<String>,
    paths: Vec<String>,
    note: Option<String>,
) -> Result<Vec<FileTransferDto>, String> {
    let ids: Vec<DeviceId> = peer_ids
        .into_iter()
        .map(|s| DeviceId::from_hex(&s))
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    let pbs: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
    let snaps = state
        .engine
        .send_files_to_peers(ids, pbs, note)
        .await
        .map_err(|e| e.to_string())?;
    Ok(snaps.iter().map(FileTransferDto::from).collect())
}

#[tauri::command]
async fn accept_transfer(
    state: State<'_, Arc<AppState>>,
    transfer_id: String,
    save_dir: Option<String>,
) -> Result<(), String> {
    let id = Uuid::parse_str(&transfer_id).map_err(|e| e.to_string())?;
    let override_dir = save_dir
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from);
    state
        .engine
        .accept_transfer(id, override_dir)
        .await
        .map_err(|e| e.to_string())?;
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

#[tauri::command]
fn set_transfer_prefs(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    auto_accept_files: bool,
    download_dir: String,
) {
    let clean = download_dir.trim().to_string();
    let dir_opt = if clean.is_empty() {
        None
    } else {
        Some(PathBuf::from(&clean))
    };
    {
        let mut prefs = state.prefs.write().expect("prefs");
        prefs.auto_accept_files = auto_accept_files;
        prefs.download_dir = if clean.is_empty() { None } else { Some(clean) };
    }
    state
        .engine
        .set_transfer_config(auto_accept_files, dir_opt);
    state.save_prefs();
    let _ = app.emit("unisync://changed", ());
}

#[tauri::command]
fn reveal_path(path: String) -> Result<(), String> {
    open_in_os(Path::new(&path), true)
}

#[tauri::command]
fn open_path(path: String) -> Result<(), String> {
    open_in_os(Path::new(&path), false)
}

// -----------------------------------------------------------------------------
// Tauri Commands — Sparkle Self-Update
// -----------------------------------------------------------------------------

#[tauri::command]
async fn check_for_updates(
    state: State<'_, Arc<AppState>>,
    feed_url_override: Option<String>,
    interactive_native: bool,
) -> Result<UpdateCheckDto, String> {
    let feed_url = feed_url_override
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| state.prefs.read().expect("prefs").sparkle_feed_url.clone());

    #[cfg(target_os = "macos")]
    if interactive_native && is_native_sparkle_available() {
        let _ = check_native_sparkle_updates();
    }
    #[cfg(not(target_os = "macos"))]
    let _ = interactive_native;

    let current = env!("CARGO_PKG_VERSION");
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
        native_sparkle_active: native_sparkle_active(),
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
    #[cfg(target_os = "macos")]
    if is_native_sparkle_available() {
        if check_native_sparkle_updates() {
            return Ok("Opened native macOS Sparkle 2 updater".into());
        }
    }

    let feed_url = feed_url_override
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| state.prefs.read().expect("prefs").sparkle_feed_url.clone());

    let pub_key = pinned_sparkle_public_key().ok_or_else(|| {
        "This local dev build does not have a pinned Sparkle Ed25519 key (SUPublicEDKey). Install an official signed CI release from GitHub Releases.".to_string()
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
    let downloaded = download_and_verify_update(&check, pub_key, &updates_dir, move |done, total| {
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

    apply_verified_update(&downloaded).map_err(|e| e.to_string())
}

#[tauri::command]
fn set_update_prefs(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    auto_check_updates: bool,
    feed_url: String,
) {
    {
        let mut prefs = state.prefs.write().expect("prefs");
        prefs.auto_check_updates = auto_check_updates;
        let clean = feed_url.trim();
        prefs.sparkle_feed_url = if clean.is_empty() {
            default_feed_url()
        } else {
            clean.to_string()
        };
    }
    state.save_prefs();
    let _ = app.emit("unisync://changed", ());
}

// -----------------------------------------------------------------------------
// Tauri Commands — External Script Plugins & Authenticated MCP Server
// -----------------------------------------------------------------------------

#[tauri::command]
fn list_plugins(state: State<'_, Arc<AppState>>) -> Result<Vec<PluginDto>, String> {
    let discovered = state.plugin_host.discover().map_err(|e| e.to_string())?;
    Ok(discovered
        .into_iter()
        .map(|p| {
            let (approved, needs_reapproval) = match state.plugin_host.check_approval(&p.manifest) {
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
}

#[tauri::command]
fn approve_plugin(
    state: State<'_, Arc<AppState>>,
    plugin_id: String,
    version: String,
) -> Result<(), String> {
    state
        .plugin_host
        .approve(&plugin_id, &version)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn revoke_plugin(state: State<'_, Arc<AppState>>, plugin_id: String) -> Result<(), String> {
    state
        .plugin_host
        .revoke(&plugin_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn run_plugin_on_item(
    state: State<'_, Arc<AppState>>,
    plugin_id: String,
    item_id: String,
) -> Result<String, String> {
    let id = Uuid::parse_str(&item_id).map_err(|e| e.to_string())?;
    let rec = state
        .engine
        .storage()
        .get_item(id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "item not found".to_string())?;
    let input = PluginInput::from_record(&rec);
    let action = state
        .plugin_host
        .run_plugin(&plugin_id, &input)
        .await
        .map_err(|e| e.to_string())?;

    match action {
        PluginAction::ReplaceClipboard { text, html } => {
            state
                .engine
                .edit_text(id, text, html)
                .await
                .map_err(|e| e.to_string())?;
            Ok("Plugin updated clipboard item".into())
        }
        PluginAction::NewPaste { text, html, tags } => {
            let probe = ClipboardProbe {
                source_app_name: Some(format!("Plugin: {plugin_id}")),
                ..Default::default()
            };
            if let Some(saved) = state
                .engine
                .capture_local_text(text, html, None, &probe)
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
            open_in_os(Path::new(&url), false)?;
            Ok(format!("Opened {url}"))
        }
        PluginAction::NoOp => Ok("Plugin completed".into()),
    }
}

#[tauri::command]
async fn set_mcp_enabled(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    enabled: bool,
) -> Result<StatusDto, String> {
    if !enabled {
        if let Some(srv) = state.mcp_server.lock().expect("mcp lock").take() {
            srv.shutdown();
        }
        state.prefs.write().expect("prefs").mcp_enabled = false;
        state.save_prefs();
        let _ = app.emit("unisync://changed", ());
        return Ok(state.build_status_dto());
    }

    let already_running = state.mcp_server.lock().expect("mcp lock").is_some();
    if !already_running {
        let handler =
            Arc::new(McpHandler::open(&state.data_dir).map_err(|e| e.to_string())?);
        let (_, token) = load_or_create_mcp_token(&state.data_dir).map_err(|e| e.to_string())?;
        let preferred = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 14130);
        let srv = match spawn_http_mcp_server(preferred, token.clone(), handler.clone()).await {
            Ok(s) => s,
            Err(_) => {
                let fallback = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
                spawn_http_mcp_server(fallback, token, handler)
                    .await
                    .map_err(|e| e.to_string())?
            }
        };
        *state.mcp_server.lock().expect("mcp lock") = Some(srv);
    }

    state.prefs.write().expect("prefs").mcp_enabled = true;
    state.save_prefs();
    let _ = app.emit("unisync://changed", ());
    Ok(state.build_status_dto())
}

// -----------------------------------------------------------------------------
// Tauri Commands — Setup & Settings
// -----------------------------------------------------------------------------

#[tauri::command]
fn complete_setup(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    device_name: String,
    enable_capture: bool,
    autostart: bool,
) -> Result<(), String> {
    let clean_name = device_name.trim().to_string();
    if !clean_name.is_empty() {
        state.engine.update_device_name(clean_name.clone());
    }
    {
        let mut prefs = state.prefs.write().expect("prefs");
        prefs.setup_completed = true;
        prefs.capture_enabled = enable_capture;
        if !clean_name.is_empty() {
            prefs.device_name = Some(clean_name);
        }
        prefs.autostart = autostart;
        state.engine.update_privacy_config(PrivacyPolicyConfig {
            capture_enabled: prefs.capture_enabled,
            excluded_app_ids: Vec::new(),
            excluded_app_substrings: prefs.excluded_apps.clone(),
        });
    }
    if autostart {
        let _ = apply_os_autostart(true);
    }
    state.save_prefs();
    let _ = app.emit("unisync://changed", ());
    Ok(())
}

#[tauri::command]
fn set_device_name(app: AppHandle, state: State<'_, Arc<AppState>>, device_name: String) {
    let clean = device_name.trim().to_string();
    if clean.is_empty() {
        return;
    }
    state.engine.update_device_name(clean.clone());
    state.prefs.write().expect("prefs").device_name = Some(clean);
    state.save_prefs();
    let _ = app.emit("unisync://changed", ());
}

#[tauri::command]
fn set_capture_enabled(app: AppHandle, state: State<'_, Arc<AppState>>, enabled: bool) {
    {
        let mut prefs = state.prefs.write().expect("prefs");
        prefs.capture_enabled = enabled;
        state.engine.update_privacy_config(PrivacyPolicyConfig {
            capture_enabled: prefs.capture_enabled,
            excluded_app_ids: Vec::new(),
            excluded_app_substrings: prefs.excluded_apps.clone(),
        });
    }
    state.save_prefs();
    let _ = app.emit("unisync://changed", ());
}

#[tauri::command]
fn set_hotkey(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    hotkey: String,
) -> Result<(), String> {
    let clean = hotkey.trim().to_string();
    if clean.is_empty() {
        return Err("hotkey cannot be empty".into());
    }
    let old = state.prefs.read().expect("prefs").hotkey.clone();
    let _ = app.global_shortcut().unregister(old.as_str());
    app.global_shortcut()
        .register(clean.as_str())
        .map_err(|e| {
            let _ = app.global_shortcut().register(old.as_str());
            format!("failed to register hotkey '{clean}': {e}")
        })?;
    state.prefs.write().expect("prefs").hotkey = clean;
    state.save_prefs();
    let _ = app.emit("unisync://changed", ());
    Ok(())
}

#[tauri::command]
fn set_local_only_delete(state: State<'_, Arc<AppState>>, local_only: bool) {
    state.prefs.write().expect("prefs").local_only_delete = local_only;
    state.save_prefs();
}

#[tauri::command]
fn set_url_previews_enabled(state: State<'_, Arc<AppState>>, enabled: bool) {
    state.prefs.write().expect("prefs").url_previews_enabled = enabled;
    state.engine.set_url_previews_enabled(enabled);
    state.save_prefs();
}

#[tauri::command]
fn set_incoming_sync_toasts(state: State<'_, Arc<AppState>>, enabled: bool) {
    state.prefs.write().expect("prefs").incoming_sync_toasts = enabled;
    state.save_prefs();
}

#[tauri::command]
fn set_retention_policy(
    state: State<'_, Arc<AppState>>,
    media_ttl_days: u32,
    max_storage_mb: u32,
) {
    let days = media_ttl_days.clamp(1, 365);
    let mb = max_storage_mb.clamp(128, 102_400);
    {
        let mut prefs = state.prefs.write().expect("prefs");
        prefs.media_ttl_days = days;
        prefs.max_storage_mb = mb;
    }
    state.engine.set_retention_policy(
        (days as u64) * 24 * 60 * 60 * 1000,
        (mb as u64) * 1024 * 1024,
    );
    state.save_prefs();
}

#[tauri::command]
fn set_excluded_apps(state: State<'_, Arc<AppState>>, apps: Vec<String>) {
    {
        let mut prefs = state.prefs.write().expect("prefs");
        prefs.excluded_apps = apps.clone();
        state.engine.update_privacy_config(PrivacyPolicyConfig {
            capture_enabled: prefs.capture_enabled,
            excluded_app_ids: Vec::new(),
            excluded_app_substrings: apps,
        });
    }
    state.save_prefs();
}

fn apply_os_autostart(enabled: bool) -> Result<(), String> {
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
fn set_autostart(state: State<'_, Arc<AppState>>, enabled: bool) -> Result<(), String> {
    apply_os_autostart(enabled)?;
    state.prefs.write().expect("prefs").autostart = enabled;
    state.save_prefs();
    Ok(())
}

#[tauri::command]
fn configure_relay(
    state: State<'_, Arc<AppState>>,
    url: Option<String>,
    token: Option<String>,
) {
    {
        let mut prefs = state.prefs.write().expect("prefs");
        prefs.relay_url = url.clone();
        prefs.relay_token = token.clone();
    }
    state.engine.configure_relay(url, token);
    state.save_prefs();
}

#[tauri::command]
fn export_backup(
    state: State<'_, Arc<AppState>>,
    path: String,
    passphrase: String,
) -> Result<(), String> {
    let bytes = state
        .engine
        .export_backup(&passphrase)
        .map_err(|e| e.to_string())?;
    std::fs::write(path, bytes).map_err(|e| e.to_string())
}

#[tauri::command]
fn import_backup(
    state: State<'_, Arc<AppState>>,
    path: String,
    passphrase: String,
) -> Result<usize, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    state
        .engine
        .import_backup(&bytes, &passphrase)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn hide_picker(app: AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.hide();
    }
}

pub fn run() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter("unisync=info,warn")
        .try_init();

    let data_dir = ProjectDirs::from("org", "unisync", "UniSync")
        .map(|d| d.data_local_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from(".unisync-data"));
    let _ = std::fs::create_dir_all(&data_dir);

    let mut prefs: DesktopPrefs = std::fs::read_to_string(data_dir.join("desktop_prefs.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();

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

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, _shortcut, event| {
                    if event.state == ShortcutState::Pressed {
                        toggle_main_window(app);
                    }
                })
                .build(),
        )
        .setup(move |app| {
            let handle = app.handle().clone();
            let engine = tauri::async_runtime::block_on(UniSyncEngine::start(cfg))
                .map_err(|e| format!("failed to start UniSyncEngine: {e}"))?;

            if engine.active_members().len() == 1 {
                let real_name = prefs
                    .device_name
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(detect_os_device_name);
                engine.update_device_name(real_name);
            }
            if !prefs.setup_completed && engine.active_members().len() > 1 {
                prefs.setup_completed = true;
                engine.update_privacy_config(PrivacyPolicyConfig {
                    capture_enabled: prefs.capture_enabled,
                    excluded_app_ids: Vec::new(),
                    excluded_app_substrings: prefs.excluded_apps.clone(),
                });
            }

            #[cfg(target_os = "macos")]
            if prefs.auto_check_updates && is_native_sparkle_available() {
                let _ = start_native_sparkle();
            }

            #[cfg(windows)]
            let clipboard_service = {
                let staging = data_dir.join("staging");
                let eng_clone = engine.clone();
                match tauri::async_runtime::block_on(async move {
                    WindowsClipboardService::start(eng_clone, staging)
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
                let eng_clone = engine.clone();
                match tauri::async_runtime::block_on(async move {
                    MacosClipboardService::start(eng_clone)
                }) {
                    Ok(svc) => Some(svc),
                    Err(e) => {
                        warn!("MacosClipboardService failed to start: {e}");
                        None
                    }
                }
            };

            #[cfg(target_os = "linux")]
            {
                let _ = spawn_linux_clipboard_monitor(engine.clone());
            }

            let plugins_dir = data_dir.join("plugins");
            let _ = std::fs::create_dir_all(&plugins_dir);
            let plugin_host = PluginHost::new(plugins_dir, data_dir.join("plugin_approvals.json"));

            let app_state = Arc::new(AppState {
                engine: engine.clone(),
                data_dir: data_dir.clone(),
                prefs: RwLock::new(prefs.clone()),
                connected_tiers: RwLock::new(HashMap::new()),
                discovered: RwLock::new(HashMap::new()),
                plugin_host,
                mcp_server: Mutex::new(None),
                #[cfg(windows)]
                clipboard: Mutex::new(clipboard_service),
                #[cfg(target_os = "macos")]
                _mac_clipboard: Mutex::new(mac_clipboard_service),
            });

            // Auto-start authenticated MCP server if user previously enabled it
            if prefs.mcp_enabled {
                let st_mcp = app_state.clone();
                tauri::async_runtime::spawn(async move {
                    if let (Ok(handler), Ok((_, token))) = (
                        McpHandler::open(&st_mcp.data_dir),
                        load_or_create_mcp_token(&st_mcp.data_dir),
                    ) {
                        let preferred = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 14130);
                        if let Ok(srv) =
                            spawn_http_mcp_server(preferred, token, Arc::new(handler)).await
                        {
                            *st_mcp.mcp_server.lock().expect("mcp lock") = Some(srv);
                        }
                    }
                });
            }

            // Subscribe to engine events -> push UI refresh, remote sync toasts & file transfer progress
            {
                let mut rx = engine.subscribe();
                let st = app_state.clone();
                let ev_handle = handle.clone();
                tauri::async_runtime::spawn(async move {
                    loop {
                        match rx.recv().await {
                            Ok(EngineEvent::PeerConnected {
                                device_id, tier, ..
                            }) => {
                                st.connected_tiers
                                    .write()
                                    .expect("tiers")
                                    .insert(device_id, tier);
                                let _ = ev_handle.emit("unisync://changed", ());
                            }
                            Ok(EngineEvent::PeerDisconnected { device_id }) => {
                                st.connected_tiers
                                    .write()
                                    .expect("tiers")
                                    .remove(&device_id);
                                let _ = ev_handle.emit("unisync://changed", ());
                            }
                            Ok(EngineEvent::PeerDiscovered(peer)) => {
                                st.discovered
                                    .write()
                                    .expect("disc")
                                    .insert(peer.device_id, peer);
                                let _ = ev_handle.emit("unisync://changed", ());
                            }
                            Ok(EngineEvent::RemotePasteReceived(rec)) => {
                                #[cfg(target_os = "linux")]
                                if let Some(plain) = rec.plain_text_preview() {
                                    let _ = write_clipboard_text(&plain);
                                }
                                if st.prefs.read().expect("prefs").incoming_sync_toasts {
                                    let sender = st.peer_name_for(rec.origin_device_id);
                                    let preview = rec
                                        .plain_text_preview()
                                        .unwrap_or_else(|| format!("{:?}", rec.primary_type));
                                    let short: String = preview.chars().take(60).collect();
                                    let _ = ev_handle.emit(
                                        "unisync://remote-toast",
                                        format!("Synced from {sender}: {short}"),
                                    );
                                }
                                let _ = ev_handle.emit("unisync://changed", ());
                            }
                            Ok(EngineEvent::FileTransferUpdated(snap)) => {
                                let dto = FileTransferDto::from(&snap);
                                let _ = ev_handle.emit("unisync://transfer", dto);
                            }
                            Ok(_) => {
                                let _ = ev_handle.emit("unisync://changed", ());
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                                let _ = ev_handle.emit("unisync://changed", ());
                            }
                        }
                    }
                });
            }

            app.manage(app_state.clone());

            // Register global shortcut (`Ctrl+Shift+V` / `Cmd+Shift+V`)
            if let Err(e) = app.global_shortcut().register(prefs.hotkey.as_str()) {
                warn!("failed registering global shortcut {}: {e}", prefs.hotkey);
            }

            // Build system tray / menu bar icon with Sparkle "Check for Updates…"
            let show_item =
                MenuItem::with_id(app, "show", "Show UniSync", true, None::<&str>)?;
            let update_item = MenuItem::with_id(
                app,
                "updates",
                "Check for Updates… (Sparkle)",
                true,
                None::<&str>,
            )?;
            let quit_item =
                MenuItem::with_id(app, "quit", "Quit UniSync", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show_item, &update_item, &quit_item])?;

            let _tray = TrayIconBuilder::new()
                .icon(app.default_window_icon().cloned().expect("default icon"))
                .tooltip("UniSync — Universal E2EE Clipboard & File Sharing")
                .menu(&menu)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "show" => toggle_main_window(app),
                    "updates" => {
                        #[cfg(target_os = "macos")]
                        if is_native_sparkle_available() {
                            let _ = check_native_sparkle_updates();
                            return;
                        }
                        show_standard_window(app, false);
                        let _ = app.emit("unisync://open-updates", ());
                    }
                    "quit" => {
                        let st = app.state::<Arc<AppState>>();
                        if let Some(srv) = st.mcp_server.lock().expect("mcp").take() {
                            srv.shutdown();
                        }
                        st.engine.shutdown();
                        app.exit(0);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        toggle_main_window(tray.app_handle());
                    }
                })
                .build(app)?;

            // Show centered Standard App Window on interactive launch unless `--minimized` was passed
            let start_minimized = std::env::args().any(|a| a == "--minimized");
            if start_minimized {
                if let Some(win) = handle.get_webview_window("main") {
                    let _ = win.hide();
                }
            } else {
                show_standard_window(&handle, true);
            }

            info!("UniSync Desktop ready (Standard App Window + Sparkle + Unlimited File Transfers)");
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_status,
            search_items,
            paste_item,
            paste_sequential,
            capture_dropped_files,
            delete_item,
            restore_item,
            set_pinned,
            set_tags,
            edit_text,
            run_ocr,
            start_pairing_acceptor,
            pair_with_pin,
            pair_with_qr_uri,
            get_discovered_peers,
            revoke_device,
            complete_setup,
            set_device_name,
            set_capture_enabled,
            set_hotkey,
            set_local_only_delete,
            set_url_previews_enabled,
            set_incoming_sync_toasts,
            set_retention_policy,
            set_excluded_apps,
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
        ])
        .build(tauri::generate_context!())
        .expect("error building UniSync desktop")
        .run(|app, event| {
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen {
                has_visible_windows,
                ..
            } = event
            {
                if !has_visible_windows {
                    show_standard_window(app, false);
                }
            }
            #[cfg(not(target_os = "macos"))]
            let _ = (app, event);
        });
}
