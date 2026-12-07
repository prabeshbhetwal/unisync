use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{
    AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, State, Theme as WindowTheme,
    WindowEvent,
};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};
use tracing::{info, warn};
use unisync_core::{
    DiscoveredPeer, EngineConfig, EngineEvent, PrivacyPolicyConfig, SearchFilter, UniSyncEngine,
};
use unisync_protocol::{
    ColorInfo, DeviceId, HlcTimestamp, PairingMode, PasteRecord, PasteRepresentation, PasteType,
    PlatformKind, TransportTier,
};
use uuid::Uuid;

mod manual_capture;

#[cfg(windows)]
use unisync_platform_windows::{
    recognize_text_from_image_bytes, set_autostart as platform_set_autostart,
    simulate_paste_ctrl_v, WindowsClipboardService,
};

#[cfg(target_os = "macos")]
use unisync_platform_macos::{
    recognize_text_from_image_bytes as mac_vision_ocr, set_autostart as mac_set_autostart,
    simulate_paste_cmd_v, write_record_to_pasteboard as mac_write_record,
    write_text_with_origin as mac_write_text_plain, MacosClipboardService,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PickerLayout {
    CompactPopover,
    BottomStrip,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Theme {
    #[default]
    System,
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Density {
    #[default]
    Comfortable,
    Compact,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(default)]
struct Appearance {
    theme: Theme,
    accent: Accent,
    density: Density,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
struct DesktopPrefs {
    picker_layout: PickerLayout,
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
    #[serde(flatten)]
    appearance: Appearance,
    remote_arrivals: bool,
}

impl Default for DesktopPrefs {
    fn default() -> Self {
        Self {
            picker_layout: PickerLayout::CompactPopover,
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
            appearance: Appearance::default(),
            remote_arrivals: true,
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
    rich_source: Option<String>,
    source_app_id: Option<String>,
    source_app_name: Option<String>,
    is_code_snippet: bool,
    code_language: Option<String>,
    color_info: Option<ColorInfo>,
    is_pinned: bool,
    tags: Vec<String>,
    ocr_text: Option<String>,
    total_size_bytes: u64,
    file_name: Option<String>,
    file_entries: Vec<FileEntryDto>,
    thumbnail_data_url: Option<String>,
    image_width: Option<u32>,
    image_height: Option<u32>,
    mime_type: Option<String>,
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
struct StatusDto {
    device_id: String,
    device_name: String,
    platform: String,
    circle_id: String,
    circle_epoch: u64,
    quic_addr: String,
    iroh_node_id: Option<String>,
    capture_enabled: bool,
    setup_completed: bool,
    picker_layout: PickerLayout,
    hotkey: String,
    local_only_delete: bool,
    autostart: bool,
    relay_url: Option<String>,
    excluded_apps: Vec<String>,
    peers: Vec<PeerDto>,
    #[serde(flatten)]
    appearance: Appearance,
    capture_now_available: bool,
    native_clipboard: bool,
    remote_arrivals: bool,
}

#[derive(Clone, Serialize)]
struct ItemArrived {
    item_id: String,
    origin_device_name: String,
    primary_type: String,
    preview: String,
}

struct AppState {
    engine: Arc<UniSyncEngine>,
    data_dir: PathBuf,
    prefs: RwLock<DesktopPrefs>,
    prefs_writer: Mutex<()>,
    paste_lock: tokio::sync::Mutex<()>,
    connected_tiers: RwLock<HashMap<DeviceId, TransportTier>>,
    discovered: RwLock<HashMap<DeviceId, DiscoveredPeer>>,
    #[cfg(windows)]
    clipboard: Mutex<Option<WindowsClipboardService>>,
    #[cfg(target_os = "macos")]
    _mac_clipboard: Mutex<Option<MacosClipboardService>>,
}

impl AppState {
    fn save_prefs(&self) {
        if let Err(error) = self.persist_prefs() {
            warn!("failed saving desktop preferences: {error}");
        }
    }

    fn persist_prefs(&self) -> Result<(), String> {
        let _writer = self.prefs_writer.lock().expect("prefs writer");
        let prefs = self.prefs.read().expect("prefs lock");
        let json = serde_json::to_vec_pretty(&*prefs).map_err(|e| e.to_string())?;
        let temp = self.data_dir.join("desktop_prefs.json.tmp");
        std::fs::write(&temp, json).map_err(|e| e.to_string())?;
        std::fs::rename(temp, self.data_dir.join("desktop_prefs.json")).map_err(|e| e.to_string())
    }

    fn record(&self, item_id: &str) -> Result<PasteRecord, String> {
        let id = Uuid::parse_str(item_id).map_err(|e| e.to_string())?;
        self.engine
            .storage()
            .get_item(id)
            .map_err(|e| e.to_string())?
            .filter(|record| !record.is_deleted)
            .ok_or_else(|| "Clipboard item is no longer available".to_string())
    }

    fn peer_name_for(&self, id: DeviceId) -> String {
        self.engine
            .active_members()
            .into_iter()
            .find(|m| m.device_id == id)
            .map(|m| m.device_name)
            .unwrap_or_else(|| id.to_hex()[..8].to_string())
    }

    fn record_to_dto(&self, rec: &PasteRecord) -> PasteItemDto {
        let html_content = rec
            .representations
            .iter()
            .find(|r| r.rep_type == PasteType::Html)
            .and_then(|r| r.inline_data.as_ref())
            .and_then(|b| std::str::from_utf8(b).ok())
            .map(|s| s.to_string());

        let blob_ref = rec.representations.iter().find_map(|r| r.blob_ref.as_ref());
        let rich_source = html_content.clone().or_else(|| {
            rec.representations
                .iter()
                .find(|r| r.rep_type == PasteType::Rtf)
                .and_then(|r| r.inline_data.as_ref())
                .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
        });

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
            rich_source,
            source_app_id: rec.source_app_id.clone(),
            source_app_name: rec.source_app_name.clone(),
            is_code_snippet: rec.is_code_snippet,
            code_language: rec.code_language.clone(),
            color_info: rec.color_info.clone(),
            is_pinned: rec.is_pinned,
            tags: rec.tags.clone(),
            ocr_text: rec.ocr_text.clone(),
            total_size_bytes: rec.total_size_bytes,
            file_name,
            file_entries,
            thumbnail_data_url,
            image_width: blob_ref.and_then(|blob| blob.image_width),
            image_height: blob_ref.and_then(|blob| blob.image_height),
            mime_type: rec
                .representations
                .iter()
                .find(|r| r.rep_type == rec.primary_type)
                .map(|r| r.mime_type.clone()),
            blob_cached_locally,
        }
    }

    async fn write_to_os_clipboard(
        &self,
        rec: PasteRecord,
        plain_text_only: bool,
    ) -> Result<(), String> {
        #[cfg(windows)]
        {
            if let Some(svc) = self.clipboard.lock().expect("clip lock").as_ref() {
                svc.write_record(rec, plain_text_only);
                return Ok(());
            }
            Err("The Windows clipboard service is unavailable".into())
        }
        #[cfg(target_os = "macos")]
        {
            if plain_text_only {
                let plain = rec
                    .plain_text_preview()
                    .ok_or("No plain text is available")?;
                mac_write_text_plain(&rec.id.to_string(), Some(&plain), None, None)
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            } else {
                mac_write_record(&self.engine, &rec)
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            }
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let _ = plain_text_only;
            let text = rec
                .plain_text_preview()
                .ok_or("No plain text is available")?;
            manual_capture::write_linux_text(text).await
        }
    }
}

fn apply_theme(app: &AppHandle, theme: Theme) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.set_theme(match theme {
            Theme::System => None,
            Theme::Dark => Some(WindowTheme::Dark),
            Theme::Light => Some(WindowTheme::Light),
        });
    }
}

#[tauri::command]
fn open_standard(app: AppHandle, page: Option<String>) {
    let Some(win) = app.get_webview_window("main") else {
        return;
    };
    let _ = win.set_decorations(true);
    let _ = win.set_always_on_top(false);
    let _ = win.set_skip_taskbar(false);
    let _ = win.set_resizable(true);
    let _ = win.set_min_size(Some(LogicalSize::new(760.0, 540.0)));
    let _ = win.set_size(LogicalSize::new(1040.0, 720.0));
    let _ = win.center();
    let _ = win.unminimize();
    let _ = win.show();
    let _ = win.set_focus();
    let surface = match page.as_deref() {
        Some("circle") => "circle",
        Some("settings") => "settings",
        _ => "standard",
    };
    let _ = app.emit("unisync://picker-shown", surface);
}

fn position_and_show_picker(app: &AppHandle, layout: &PickerLayout) {
    let Some(win) = app.get_webview_window("main") else {
        return;
    };

    let _ = win.set_min_size(None::<LogicalSize<f64>>);
    let _ = win.set_decorations(false);
    let _ = win.set_skip_taskbar(true);
    let _ = win.set_always_on_top(true);
    let _ = win.set_resizable(false);
    let cursor = win.cursor_position().ok();
    let monitor = cursor
        .and_then(|pos| win.monitor_from_point(pos.x, pos.y).ok().flatten())
        .or_else(|| win.current_monitor().ok().flatten());
    let strip = matches!(layout, PickerLayout::BottomStrip);
    if let Some(monitor) = monitor {
        let scale = monitor.scale_factor();
        let work = monitor.work_area();
        let size = work.size.to_logical::<f64>(scale);
        let pos = work.position.to_logical::<f64>(scale);
        let (width, height, x, y) = if strip {
            (
                (size.width - 48.0).max(400.0),
                236.0,
                pos.x + 24.0,
                pos.y + size.height - 236.0,
            )
        } else {
            let point = cursor.map(|p| p.to_logical::<f64>(scale)).unwrap_or(pos);
            let height = size.height.min(560.0);
            let x = point.x.clamp(pos.x, pos.x + (size.width - 400.0).max(0.0));
            let y = point.y.clamp(pos.y, pos.y + size.height - height);
            (400.0, height, x, y)
        };
        let _ = win.set_size(LogicalSize::new(width, height));
        let _ = win.set_position(LogicalPosition::new(x, y));
    }

    let _ = win.unminimize();
    let _ = win.show();
    let _ = win.set_focus();
    let _ = app.emit(
        "unisync://picker-shown",
        if strip { "strip" } else { "popover" },
    );
}

fn toggle_picker(app: &AppHandle) {
    let Some(win) = app.get_webview_window("main") else {
        return;
    };
    let visible = win.is_visible().unwrap_or(false);
    let minimized = win.is_minimized().unwrap_or(false);
    if visible && !minimized {
        let _ = win.hide();
    } else {
        let state = app.state::<Arc<AppState>>();
        let prefs = state.prefs.read().expect("prefs lock");
        if prefs.setup_completed {
            position_and_show_picker(app, &prefs.picker_layout);
        } else {
            open_standard(app.clone(), None);
        }
    }
}

// -----------------------------------------------------------------------------
// Tauri Commands
// -----------------------------------------------------------------------------

#[tauri::command]
fn get_status(state: State<'_, Arc<AppState>>) -> StatusDto {
    let prefs = state.prefs.read().expect("prefs lock").clone();
    let tiers = state.connected_tiers.read().expect("tiers lock").clone();
    let self_id = state.engine.device_id();
    let snap = state.engine.circle_snapshot();
    let (circle_id, circle_epoch) = snap
        .as_ref()
        .map(|s| {
            (
                s.latest_epoch.body.circle_id.to_hex(),
                s.latest_epoch.body.epoch,
            )
        })
        .unwrap_or_else(|| (String::new(), 0));

    let peers = state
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

    let prof = state.engine.local_profile();
    StatusDto {
        device_id: self_id.to_hex(),
        device_name: prof.device_name,
        platform: prof.platform.display_name().to_string(),
        circle_id,
        circle_epoch,
        quic_addr: state.engine.local_quic_addr().to_string(),
        iroh_node_id: state.engine.iroh_node_id(),
        capture_enabled: prefs.setup_completed && prefs.capture_enabled,
        setup_completed: prefs.setup_completed,
        picker_layout: prefs.picker_layout,
        hotkey: prefs.hotkey,
        local_only_delete: prefs.local_only_delete,
        autostart: prefs.autostart,
        relay_url: prefs.relay_url,
        excluded_apps: prefs.excluded_apps,
        peers,
        appearance: prefs.appearance,
        capture_now_available: true,
        native_clipboard: cfg!(any(windows, target_os = "macos")),
        remote_arrivals: prefs.remote_arrivals,
    }
}

#[tauri::command]
fn get_appearance(state: State<'_, Arc<AppState>>) -> Appearance {
    state.prefs.read().expect("prefs").appearance
}

#[tauri::command]
fn set_appearance(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    theme: Theme,
    accent: Accent,
    density: Density,
) -> Result<(), String> {
    state.prefs.write().expect("prefs").appearance = Appearance {
        theme,
        accent,
        density,
    };
    state.persist_prefs()?;
    apply_theme(&app, theme);
    Ok(())
}

#[tauri::command]
fn set_remote_arrivals(state: State<'_, Arc<AppState>>, enabled: bool) -> Result<(), String> {
    state.prefs.write().expect("prefs").remote_arrivals = enabled;
    state.persist_prefs()
}

async fn capture_clipboard(state: &Arc<AppState>) -> Result<bool, String> {
    let prefs = state.prefs.read().expect("prefs").clone();
    if !prefs.setup_completed || !prefs.capture_enabled {
        return Err("Resume clipboard capture to add the current clipboard".into());
    }
    let policy = PrivacyPolicyConfig {
        capture_enabled: true,
        excluded_app_ids: Vec::new(),
        excluded_app_substrings: prefs.excluded_apps,
    };
    let snapshot = tokio::task::spawn_blocking(move || manual_capture::read(&policy))
        .await
        .map_err(|e| e.to_string())??;
    let engine = &state.engine;
    let result = if !snapshot.files.is_empty() {
        engine
            .capture_local_files(snapshot.files, &snapshot.probe)
            .await
    } else if let Some((data, mime, width, height)) = snapshot.image {
        engine
            .capture_local_image(data, mime, width, height, None, &snapshot.probe)
            .await
    } else if let Some(text) = snapshot.text {
        engine
            .capture_local_text(text, snapshot.html, snapshot.rtf, &snapshot.probe)
            .await
    } else {
        return Ok(false);
    };
    result
        .map(|record| record.is_some())
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn capture_now(state: State<'_, Arc<AppState>>) -> Result<bool, String> {
    capture_clipboard(&state).await
}

#[tauri::command]
async fn search_items(
    state: State<'_, Arc<AppState>>,
    query: Option<String>,
    tag: Option<String>,
    paste_type: Option<String>,
    kind: Option<String>,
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
    let mut filter = SearchFilter {
        query,
        tag,
        paste_type: pt,
        pinned_only,
        limit,
        offset,
    };
    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        let Some(kind) = kind else {
            let records = state.engine.search(&filter).map_err(|e| e.to_string())?;
            return Ok(records
                .iter()
                .map(|record| state.record_to_dto(record))
                .collect());
        };
        filter.paste_type = match kind.as_str() {
            "Text" | "Code" => Some(PasteType::Text),
            "Url" => Some(PasteType::Url),
            "Image" => Some(PasteType::Image),
            "File" => Some(PasteType::File),
            "Color" => Some(PasteType::Color),
            _ => None,
        };
        if !matches!(kind.as_str(), "Text" | "Code" | "Rich") {
            let records = state.engine.search(&filter).map_err(|e| e.to_string())?;
            return Ok(records
                .iter()
                .map(|record| state.record_to_dto(record))
                .collect());
        }
        let mut skip = offset as usize;
        let take = if limit == 0 { 50 } else { limit.min(500) } as usize;
        let mut records = Vec::with_capacity(take);
        filter.limit = 100;
        filter.offset = 0;
        loop {
            let batch = state.engine.search(&filter).map_err(|e| e.to_string())?;
            let finished = batch.len() < filter.limit as usize;
            for record in batch.iter().filter(|record| clip_kind(record) == kind) {
                if skip > 0 {
                    skip -= 1;
                } else {
                    records.push(state.record_to_dto(record));
                    if records.len() == take {
                        return Ok(records);
                    }
                }
            }
            if finished {
                return Ok(records);
            }
            filter.offset += filter.limit;
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

fn clip_kind(record: &PasteRecord) -> &'static str {
    match record.primary_type {
        PasteType::Text if record.is_code_snippet => "Code",
        PasteType::Text => "Text",
        PasteType::Html | PasteType::Rtf => "Rich",
        PasteType::Url => "Url",
        PasteType::Image => "Image",
        PasteType::File => "File",
        PasteType::Color => "Color",
    }
}

#[derive(Serialize)]
struct HistorySummary {
    counts: BTreeMap<&'static str, usize>,
    tags: Vec<(String, usize)>,
    pinned: usize,
}

#[tauri::command]
async fn history_summary(state: State<'_, Arc<AppState>>) -> Result<HistorySummary, String> {
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || {
        let mut summary = HistorySummary {
            counts: BTreeMap::new(),
            tags: Vec::new(),
            pinned: 0,
        };
        let mut tags = HashMap::new();
        let mut filter = SearchFilter {
            limit: 100,
            ..Default::default()
        };
        loop {
            let batch = engine.search(&filter).map_err(|e| e.to_string())?;
            let count = batch.len();
            for record in batch {
                *summary.counts.entry(clip_kind(&record)).or_default() += 1;
                summary.pinned += usize::from(record.is_pinned);
                for tag in record.tags {
                    *tags.entry(tag).or_default() += 1;
                }
            }
            if count < filter.limit as usize {
                break;
            }
            filter.offset += filter.limit;
        }
        summary.tags = tags.into_iter().collect();
        summary
            .tags
            .sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        Ok(summary)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn get_item(state: State<'_, Arc<AppState>>, item_id: String) -> Result<PasteItemDto, String> {
    Ok(state.record_to_dto(&state.record(&item_id)?))
}

#[tauri::command]
async fn get_image(
    state: State<'_, Arc<AppState>>,
    item_id: String,
    cached_only: Option<bool>,
) -> Result<String, String> {
    let record = state.record(&item_id)?;
    let image = record
        .representations
        .iter()
        .find(|rep| rep.rep_type == PasteType::Image)
        .ok_or("No image is available")?;
    let blob = image
        .blob_ref
        .as_ref()
        .ok_or("No image data is available")?;
    let mime = match image.mime_type.as_str() {
        mime @ ("image/png" | "image/jpeg" | "image/webp" | "image/gif" | "image/bmp"
        | "image/tiff") => mime,
        _ => return Err("This image format cannot be previewed".into()),
    };
    let preview_only = cached_only.unwrap_or(false);
    let limit = if preview_only { 4 } else { 32 };
    if blob.total_size_bytes > limit * 1024 * 1024 {
        return Err("This image exceeds the full-size preview limit".into());
    }
    let bytes = if preview_only {
        state
            .engine
            .blob_store()
            .get_bytes(&blob.blob_hash)
            .map_err(|e| e.to_string())?
    } else {
        state
            .engine
            .pull_remote_blob(
                record.id,
                blob.blob_hash,
                blob.total_size_bytes,
                Some(record.origin_device_id),
            )
            .await
            .map_err(|e| e.to_string())?
    };
    Ok(format!("data:{mime};base64,{}", B64.encode(bytes)))
}

#[tauri::command]
async fn fetch_item(state: State<'_, Arc<AppState>>, item_id: String) -> Result<bool, String> {
    let record = state.record(&item_id)?;
    let blob = record
        .representations
        .iter()
        .find(|rep| rep.rep_type == PasteType::File)
        .and_then(|rep| rep.blob_ref.as_ref())
        .ok_or("No file data is available")?;
    let bytes = state
        .engine
        .pull_remote_blob(
            record.id,
            blob.blob_hash,
            blob.total_size_bytes,
            Some(record.origin_device_id),
        )
        .await
        .map_err(|e| e.to_string())?;
    if !state.engine.blob_store().has_blob(&blob.blob_hash) {
        state
            .engine
            .blob_store()
            .put_bytes(&bytes)
            .map_err(|e| e.to_string())?;
    }
    Ok(true)
}

#[tauri::command]
fn open_link(state: State<'_, Arc<AppState>>, item_id: String) -> Result<(), String> {
    let record = state.record(&item_id)?;
    if record.primary_type != PasteType::Url {
        return Err("This item is not a web link".into());
    }
    let text = record.plain_text_preview().ok_or("No URL is available")?;
    let url = tauri::Url::parse(text.trim()).map_err(|e| e.to_string())?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err("Only HTTP and HTTPS links can be opened".into());
    }
    #[cfg(windows)]
    let program = "explorer.exe";
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(not(any(windows, target_os = "macos")))]
    let program = "xdg-open";
    std::process::Command::new(program)
        .arg(url.as_str())
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}

async fn send_paste_keystroke() -> Result<(), String> {
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
    #[cfg(windows)]
    return simulate_paste_ctrl_v().map_err(|e| e.to_string());
    #[cfg(target_os = "macos")]
    return simulate_paste_cmd_v().map_err(|e| e.to_string());
    #[cfg(not(any(windows, target_os = "macos")))]
    Err("Automatic paste is unavailable on this desktop. Use the system paste shortcut.".into())
}

#[tauri::command]
async fn paste_item(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    item_id: String,
    plain_text_only: bool,
    auto_paste: bool,
) -> Result<(), String> {
    let _paste = state.paste_lock.lock().await;
    let rec = state.record(&item_id)?;
    state.write_to_os_clipboard(rec, plain_text_only).await?;

    if auto_paste {
        if let Some(win) = app.get_webview_window("main") {
            let _ = win.hide();
        }
        send_paste_keystroke().await?;
    }
    Ok(())
}

#[tauri::command]
async fn copy_value(state: State<'_, Arc<AppState>>, value: String) -> Result<(), String> {
    let _paste = state.paste_lock.lock().await;
    let device = state.engine.device_id();
    let stamp = HlcTimestamp::zero(device);
    let size = value.len() as u64;
    // Use the platform bridge so clipboard writes carry UniSync's origin marker.
    let record = PasteRecord {
        id: Uuid::now_v7(),
        origin_device_id: device,
        created_hlc: stamp,
        updated_hlc: stamp,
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
    };
    state.write_to_os_clipboard(record, true).await
}

#[tauri::command]
async fn paste_sequential(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    item_ids: Vec<String>,
    plain_text_only: bool,
) -> Result<(), String> {
    let _paste = state.paste_lock.lock().await;
    let records = item_ids
        .iter()
        .map(|id| state.record(id))
        .collect::<Result<Vec<_>, _>>()?;
    let count = records.len();
    if count == 0 {
        return Ok(());
    }
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.hide();
    }
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;

    for (index, record) in records.into_iter().enumerate() {
        state.write_to_os_clipboard(record, plain_text_only).await?;
        send_paste_keystroke().await?;
        if index + 1 < count {
            tokio::time::sleep(std::time::Duration::from_millis(920)).await;
        }
    }
    Ok(())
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
#[cfg(any(windows, target_os = "macos"))]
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
    if !text.is_empty() {
        let _ = state.engine.set_ocr_text(id, text.clone()).await;
    }
    Ok(text)
}

#[tauri::command]
#[cfg(not(any(windows, target_os = "macos")))]
async fn run_ocr(state: State<'_, Arc<AppState>>, item_id: String) -> Result<String, String> {
    use tokio::io::AsyncWriteExt;
    let rec = state.record(&item_id)?;
    let blob = rec
        .representations
        .iter()
        .find(|rep| rep.rep_type == PasteType::Image)
        .and_then(|rep| rep.blob_ref.as_ref())
        .ok_or("No image is available")?;
    let mut child = tokio::process::Command::new("tesseract")
        .args(["stdin", "stdout"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| "Install Tesseract to extract text on this desktop".to_string())?;
    let bytes = state
        .engine
        .pull_remote_blob(
            rec.id,
            blob.blob_hash,
            blob.total_size_bytes,
            Some(rec.origin_device_id),
        )
        .await
        .map_err(|e| e.to_string())?;
    let mut input = child.stdin.take().ok_or("OCR input is unavailable")?;
    let (write, output) = tokio::join!(
        async move { input.write_all(&bytes).await },
        child.wait_with_output()
    );
    write.map_err(|e| e.to_string())?;
    let output = output.map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err("Tesseract could not read this image".into());
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if !text.is_empty() {
        state
            .engine
            .set_ocr_text(rec.id, text.clone())
            .await
            .map_err(|e| e.to_string())?;
    }
    Ok(text)
}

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
            e.ip.parse::<std::net::IpAddr>()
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
    // Look up matching mDNS discovered peer so PIN pairing automatically falls back to iroh P2P if firewalled!
    let fallback_iroh = {
        let map = state.discovered.read().expect("discovered lock");
        map.values()
            .find(|p| {
                p.iroh_node_id.as_deref() == Some(trimmed)
                    || p.endpoints.iter().any(|ep| {
                        ep.ip
                            .parse::<std::net::IpAddr>()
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
                        .parse::<std::net::IpAddr>()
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
        #[cfg(windows)]
        if let Ok(exe) = std::env::current_exe() {
            let _ = platform_set_autostart(true, &exe);
        }
        #[cfg(target_os = "macos")]
        if let Ok(exe) = std::env::current_exe() {
            let _ = mac_set_autostart(true, &exe);
        }
    }
    state.save_prefs();
    let _ = app.emit("unisync://changed", ());
    Ok(())
}

#[tauri::command]
fn set_capture_enabled(app: AppHandle, state: State<'_, Arc<AppState>>, enabled: bool) {
    {
        let mut prefs = state.prefs.write().expect("prefs");
        prefs.capture_enabled = enabled && prefs.setup_completed;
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
fn set_picker_layout(app: AppHandle, state: State<'_, Arc<AppState>>, layout: PickerLayout) {
    state.prefs.write().expect("prefs").picker_layout = layout;
    state.save_prefs();
    let _ = app.emit("unisync://changed", ());
}

#[tauri::command]
fn show_strip(app: AppHandle) {
    position_and_show_picker(&app, &PickerLayout::BottomStrip);
}

#[tauri::command]
fn set_local_only_delete(state: State<'_, Arc<AppState>>, local_only: bool) {
    state.prefs.write().expect("prefs").local_only_delete = local_only;
    state.save_prefs();
}

#[tauri::command]
fn set_excluded_apps(state: State<'_, Arc<AppState>>, apps: Vec<String>) {
    {
        let mut prefs = state.prefs.write().expect("prefs");
        prefs.excluded_apps = apps.clone();
        state.engine.update_privacy_config(PrivacyPolicyConfig {
            capture_enabled: prefs.setup_completed && prefs.capture_enabled,
            excluded_app_ids: Vec::new(),
            excluded_app_substrings: apps,
        });
    }
    state.save_prefs();
}

#[tauri::command]
fn set_autostart(state: State<'_, Arc<AppState>>, enabled: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        platform_set_autostart(enabled, &exe).map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "macos")]
    {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        mac_set_autostart(enabled, &exe).map_err(|e| e.to_string())?;
    }
    state.prefs.write().expect("prefs").autostart = enabled;
    state.save_prefs();
    Ok(())
}

#[tauri::command]
fn configure_relay(state: State<'_, Arc<AppState>>, url: Option<String>, token: Option<String>) {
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

    let prefs: DesktopPrefs = std::fs::read_to_string(data_dir.join("desktop_prefs.json"))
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

    let mut cfg = EngineConfig::default_for(data_dir.clone(), device_name, platform);
    cfg.relay_url = prefs.relay_url.clone();
    cfg.relay_token = prefs.relay_token.clone();
    cfg.privacy = PrivacyPolicyConfig {
        // Hold clipboard capture paused until First-Run Setup completes!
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
                        toggle_picker(app);
                    }
                })
                .build(),
        )
        .setup(move |app| {
            let handle = app.handle().clone();
            let engine = tauri::async_runtime::block_on(UniSyncEngine::start(cfg))
                .map_err(|e| format!("failed to start UniSyncEngine: {e}"))?;

            // Keep solo circle display name synced with real OS ComputerName if previously generic
            if engine.active_members().len() == 1 {
                let real_name = prefs
                    .device_name
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(detect_os_device_name);
                engine.update_device_name(real_name);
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

            let app_state = Arc::new(AppState {
                engine: engine.clone(),
                data_dir: data_dir.clone(),
                prefs: RwLock::new(prefs.clone()),
                prefs_writer: Mutex::new(()),
                paste_lock: tokio::sync::Mutex::new(()),
                connected_tiers: RwLock::new(HashMap::new()),
                discovered: RwLock::new(HashMap::new()),
                #[cfg(windows)]
                clipboard: Mutex::new(clipboard_service),
                #[cfg(target_os = "macos")]
                _mac_clipboard: Mutex::new(mac_clipboard_service),
            });

            // Subscribe to engine events -> push UI refresh & update live peer badges
            {
                let mut rx = engine.subscribe();
                let st = app_state.clone();
                let ev_handle = handle.clone();
                tauri::async_runtime::spawn(async move {
                    loop {
                        match rx.recv().await {
                            Ok(EngineEvent::RemotePasteReceived(record)) => {
                                let name = st.peer_name_for(record.origin_device_id);
                                let preview = match record.primary_type {
                                    PasteType::Image => "Image".into(),
                                    PasteType::File => {
                                        record.plain_text_preview().unwrap_or_else(|| "File".into())
                                    }
                                    _ => record.plain_text_preview().unwrap_or_default(),
                                };
                                let arrival = ItemArrived {
                                    item_id: record.id.to_string(),
                                    origin_device_name: name,
                                    primary_type: format!("{:?}", record.primary_type),
                                    preview: preview
                                        .split_whitespace()
                                        .collect::<Vec<_>>()
                                        .join(" ")
                                        .chars()
                                        .take(80)
                                        .collect(),
                                };
                                let _ = ev_handle.emit("unisync://item-arrived", arrival);
                                let _ = ev_handle.emit("unisync://changed", ());
                            }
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

            // Build system tray / menu bar icon
            let show_item = MenuItem::with_id(app, "show", "Open UniSync", true, None::<&str>)?;
            let picker_item = MenuItem::with_id(app, "picker", "Quick picker", true, None::<&str>)?;
            let capture_item =
                MenuItem::with_id(app, "capture", "Capture now", true, None::<&str>)?;
            let circle_item =
                MenuItem::with_id(app, "circle", "Add a device…", true, None::<&str>)?;
            let settings_item =
                MenuItem::with_id(app, "settings", "Settings…", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "Quit UniSync", true, None::<&str>)?;
            let menu = Menu::with_items(
                app,
                &[
                    &show_item,
                    &picker_item,
                    &capture_item,
                    &circle_item,
                    &settings_item,
                    &quit_item,
                ],
            )?;

            let tray = TrayIconBuilder::new();
            let tray = if cfg!(target_os = "macos") {
                tray.icon_templated(tauri::image::Image::from_bytes(include_bytes!(
                    "../icons/tray.png"
                ))?)
            } else {
                tray.icon(app.default_window_icon().cloned().expect("default icon"))
            };
            let _tray = tray
                .tooltip("UniSync")
                .menu(&menu)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "show" => open_standard(app.clone(), None),
                    "picker" => toggle_picker(app),
                    "circle" | "settings" => {
                        open_standard(app.clone(), Some(event.id.as_ref().to_string()))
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
                        let st = app.state::<Arc<AppState>>();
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
                        toggle_picker(tray.app_handle());
                    }
                })
                .build(app)?;

            // Show centered native app window on interactive launch unless `--minimized` was passed
            apply_theme(&handle, prefs.appearance.theme);
            let start_minimized = std::env::args().any(|a| a == "--minimized");
            if start_minimized {
                if let Some(win) = handle.get_webview_window("main") {
                    let _ = win.hide();
                }
            } else {
                open_standard(handle.clone(), None);
            }

            info!("UniSync Desktop ready");
            Ok(())
        })
        .on_window_event(|window, event| {
            // Closing the window hides UniSync to the System Tray / Menu Bar so E2EE sync stays live
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_status,
            get_appearance,
            set_appearance,
            set_remote_arrivals,
            capture_now,
            history_summary,
            search_items,
            get_item,
            get_image,
            fetch_item,
            open_link,
            paste_item,
            copy_value,
            paste_sequential,
            delete_item,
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
            set_capture_enabled,
            set_picker_layout,
            set_local_only_delete,
            set_excluded_apps,
            set_autostart,
            configure_relay,
            export_backup,
            import_backup,
            hide_picker,
            open_standard,
            show_strip,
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
                    if let Some(win) = app.get_webview_window("main") {
                        let _ = win.show();
                        let _ = win.set_focus();
                    }
                }
            }
            #[cfg(not(target_os = "macos"))]
            let _ = (app, event);
        });
}
