//! Native mobile FFI bridge for UniSync (Android JNI + iOS C-ABI).
//!
//! Exposes the full `UniSyncEngine` (SQLCipher 4, RFC 9382 SPAKE2 pairing, Signed Device Circle,
//! 4-tier E2EE transport with mDNS + Tailscale + iroh QUIC + optional offline relay,
//! lazy 1 MiB chunked file pull, unlimited-size direct file/folder transfers, Sparkle 2.0
//! Appcast Ed25519 update checking/verification, and encrypted Argon2id backups) to Android
//! Kotlin and iOS Swift.

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::os::raw::c_char;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use tokio::runtime::Runtime;
use unisync_core::engine::DEFAULT_PIN_PAIRING_TTL_SECS;
#[cfg(target_os = "android")]
use unisync_core::engine::DEFAULT_QR_PAIRING_TTL_SECS;
use unisync_core::{
    check_sparkle_appcast, download_and_verify_update, pinned_sparkle_public_key,
    ClipboardDownloadMode, ClipboardDownloadPolicy, ClipboardProbe,
    EngineConfig, EngineEvent, SearchFilter, TransferSnapshot, UniSyncEngine, UpdateTarget,
    DEFAULT_QUIC_PORT, DEFAULT_SPARKLE_FEED_URL,
};
use unisync_presence::{
    assemble_presence, format_socket, DiagnosticsView, DiscoveredView, MemberView,
};
use unisync_protocol::{
    DeviceId, DeviceProfile, PairingMode, PasteRecord, PasteType, PlatformKind,
};
use uuid::Uuid;

struct MobileRuntime {
    rt: Runtime,
    engine: Arc<UniSyncEngine>,
    ios_clipboard_imports: Option<PathBuf>,
    #[cfg(any(target_os = "android", test))]
    clipboard_imports: Option<PathBuf>,
}

static RUNTIME_SLOT: OnceLock<Mutex<Option<MobileRuntime>>> = OnceLock::new();

// These synchronous controls must stay responsive while the runtime slot
// is held by unrelated blocking bridge calls (e.g. joining or pulling a file).
static PAIRING_ENGINE: Mutex<Option<Weak<UniSyncEngine>>> = Mutex::new(None);

type IosEventCallback = extern "C" fn(kind: u8, item_id: *const c_char);
const IOS_EVENT_CHANGED: u8 = 0;
const IOS_EVENT_REMOTE_PASTE: u8 = 1;
const IOS_EVENT_PAIRING_COMPLETED: u8 = 2;

fn slot() -> &'static Mutex<Option<MobileRuntime>> {
    RUNTIME_SLOT.get_or_init(|| Mutex::new(None))
}

#[derive(Serialize)]
struct ApiResult<T: Serialize> {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

fn ok_str<T: Serialize>(data: T) -> String {
    serde_json::to_string(&ApiResult {
        ok: true,
        data: Some(data),
        error: None,
    })
    .unwrap_or_else(|_| r#"{"ok":false,"error":"serialize failed"}"#.into())
}

fn err_str(msg: impl Into<String>) -> String {
    serde_json::to_string(&ApiResult::<serde_json::Value> {
        ok: false,
        data: None,
        error: Some(msg.into()),
    })
    .unwrap_or_else(|_| r#"{"ok":false,"error":"unknown"}"#.into())
}

fn record_to_json(engine: &UniSyncEngine, rec: &PasteRecord) -> serde_json::Value {
    let origin_name = engine
        .active_members()
        .into_iter()
        .find(|m| m.device_id == rec.origin_device_id)
        .map(|m| m.device_name)
        .unwrap_or_else(|| rec.origin_device_id.to_hex()[..8].to_string());

    let blob_ref = rec.representations.iter().find_map(|r| r.blob_ref.as_ref());

    let mut json = serde_json::json!({
        "id": rec.id.to_string(),
        "origin_device_id": rec.origin_device_id.to_hex(),
        "origin_device_name": origin_name,
        "created_ms": rec.created_hlc.physical_ms,
        "updated_ms": rec.updated_hlc.physical_ms,
        "primary_type": format!("{:?}", rec.primary_type),
        "preview_text": rec.plain_text_preview().unwrap_or_default(),
        "source_app_name": rec.source_app_name,
        "is_code_snippet": rec.is_code_snippet,
        "code_language": rec.code_language,
        "is_pinned": rec.is_pinned,
        "kept_offline": engine.clipboard_item_kept_offline(rec.id),
        "tags": rec.tags,
        "ocr_text": rec.ocr_text,
        "url_title": rec.url_title,
        "total_size_bytes": rec.total_size_bytes,
        "file_name": blob_ref.and_then(|b| b.file_name.clone()),
        "thumbnail_b64": blob_ref.and_then(|b| b.thumbnail_bytes.as_ref().map(|bytes| B64.encode(bytes))),
        "blob_cached": blob_ref.map(|b| engine.bundle_available(b)).unwrap_or(true),
    });
    let platform = engine.local_profile().platform;
    if matches!(platform, PlatformKind::Android | PlatformKind::Ios) {
        if let Some(rep) = rec
            .representations
            .iter()
            .find(|r| r.rep_type == rec.primary_type)
        {
            json["mime_type"] = serde_json::json!(rep.mime_type);
        }
    }
    if platform == PlatformKind::Android {
        if let Some(html) = rec
            .representations
            .iter()
            .find(|r| r.rep_type == PasteType::Html)
            .and_then(|r| std::str::from_utf8(r.inline_data.as_deref()?).ok())
        {
            json["clipboard_html"] = serde_json::json!(html);
        }
    }
    json
}

fn transfer_to_json(t: &TransferSnapshot) -> serde_json::Value {
    serde_json::json!({
        "transfer_id": t.transfer_id.to_string(),
        "direction": t.direction,
        "peer_device_id": t.peer_device_id.to_hex(),
        "peer_device_name": t.peer_device_name,
        "total_files": t.total_files,
        "completed_files": t.completed_files,
        "total_bytes": t.total_bytes,
        "transferred_bytes": t.transferred_bytes,
        "bytes_per_sec": t.bytes_per_sec,
        "eta_secs": t.eta_secs,
        "current_file": t.current_file,
        "status": t.status,
        "note": t.note,
        "save_dir": t.save_dir.as_ref().map(|p| p.to_string_lossy().to_string()),
        "saved_paths": t.saved_paths.iter().map(|p| p.to_string_lossy().to_string()).collect::<Vec<_>>(),
        "error": t.error,
        "created_at_ms": t.created_at_ms,
        "updated_at_ms": t.updated_at_ms,
    })
}

fn ffi_member(member: &DeviceProfile) -> MemberView {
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

async fn ffi_presence(engine: &Arc<UniSyncEngine>) -> unisync_presence::PresenceSnapshot {
    let connected = engine
        .connected_peers()
        .await
        .into_iter()
        .map(|(id, tier)| (id.to_hex(), format!("{tier:?}")))
        .collect::<Vec<_>>();
    let discovered = engine
        .discovered_peers()
        .iter()
        .map(|peer| {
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
        })
        .collect::<Vec<_>>();
    let members = engine.active_members();
    let mut diagnostics = HashMap::new();
    for member in &members {
        let diag = engine.peer_diagnostics(member.device_id);
        diagnostics.insert(
            member.device_id.to_hex(),
            DiagnosticsView {
                last_seen_ms: diag.last_seen_ms,
                last_connected_ms: diag.last_connected_ms,
                last_error: diag.last_error,
                next_retry_ms: diag.next_retry_ms,
            },
        );
    }
    assemble_presence(
        &engine.device_id().to_hex(),
        &members.iter().map(ffi_member).collect::<Vec<_>>(),
        &connected,
        &discovered,
        &diagnostics,
    )
}

fn forward_events(
    rt: &Runtime,
    engine: &Arc<UniSyncEngine>,
    on_remote_paste: Option<Arc<dyn Fn(String) + Send + Sync>>,
    on_state_change: Option<Arc<dyn Fn() + Send + Sync>>,
    on_ios_event: Option<IosEventCallback>,
) {
    let eng_clone = engine.clone();
    let mut rx = engine.subscribe();

    rt.spawn(async move {
        loop {
            match rx.recv().await {
                Ok(EngineEvent::RemotePasteReceived(rec)) => {
                    if let Some(cb) = on_ios_event {
                        let id = CString::new(rec.id.to_string()).expect("UUID contains no NUL");
                        cb(IOS_EVENT_REMOTE_PASTE, id.as_ptr());
                    }
                    if let Some(cb) = &on_remote_paste {
                        cb(record_to_json(&eng_clone, &rec).to_string());
                    }
                    if let Some(cb) = &on_state_change {
                        cb();
                    }
                }
                Ok(event) => {
                    if let Some(cb) = on_ios_event {
                        let kind = if matches!(event, EngineEvent::PairingCompleted { .. }) {
                            IOS_EVENT_PAIRING_COMPLETED
                        } else {
                            IOS_EVENT_CHANGED
                        };
                        cb(kind, std::ptr::null());
                    }
                    if let Some(cb) = &on_state_change {
                        cb();
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    if let Some(cb) = on_ios_event {
                        cb(IOS_EVENT_CHANGED, std::ptr::null());
                    }
                    if let Some(cb) = &on_state_change {
                        cb();
                    }
                }
            }
        }
    });
}

/// Core shared command dispatcher used by BOTH Android JNI and iOS C-ABI.
pub mod core_bridge {
    use super::*;

    pub fn start_engine(
        data_dir: String,
        device_name: String,
        platform: PlatformKind,
        port: u16,
        on_remote_paste: Option<Arc<dyn Fn(String) + Send + Sync>>,
        on_state_change: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> String {
        start_engine_with_events(
            data_dir,
            device_name,
            platform,
            port,
            on_remote_paste,
            on_state_change,
            None,
        )
    }

    pub(super) fn start_engine_with_events(
        data_dir: String,
        device_name: String,
        platform: PlatformKind,
        port: u16,
        on_remote_paste: Option<Arc<dyn Fn(String) + Send + Sync>>,
        on_state_change: Option<Arc<dyn Fn() + Send + Sync>>,
        on_ios_event: Option<IosEventCallback>,
    ) -> String {
        let mut guard = slot().lock().expect("runtime slot");
        if guard.is_some() {
            return ok_str(serde_json::json!({ "already_running": true }));
        }

        let rt = match Runtime::new() {
            Ok(r) => r,
            Err(e) => return err_str(format!("tokio runtime failed: {e}")),
        };

        let data_dir = PathBuf::from(data_dir);
        #[cfg(any(target_os = "android", test))]
        let clipboard_imports = if platform == PlatformKind::Android {
            data_dir
                .parent()
                .map(|parent| parent.join("clipboard-imports"))
        } else {
            None
        };
        let ios_clipboard_imports =
            (platform == PlatformKind::Ios).then(|| data_dir.join("clipboard-imports"));
        let mut cfg = EngineConfig::default_for(data_dir, device_name, platform);
        cfg.bind_addr = SocketAddr::new(
            IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            if port == 0 { DEFAULT_QUIC_PORT } else { port },
        );

        let engine = match rt.block_on(UniSyncEngine::start(cfg)) {
            Ok(e) => e,
            Err(e) => return err_str(format!("engine start failed: {e}")),
        };

        forward_events(&rt, &engine, on_remote_paste, on_state_change, on_ios_event);

        let info = serde_json::json!({
            "device_id": engine.device_id().to_hex(),
            "quic_addr": engine.local_quic_addr().to_string(),
            "iroh_node_id": engine.iroh_node_id(),
            "app_version": env!("CARGO_PKG_VERSION"),
        });

        *PAIRING_ENGINE.lock().expect("pairing engine") = Some(Arc::downgrade(&engine));
        *guard = Some(MobileRuntime {
            rt,
            engine,
            ios_clipboard_imports,
            #[cfg(any(target_os = "android", test))]
            clipboard_imports,
        });
        ok_str(info)
    }

    pub fn stop_engine() -> String {
        let mut guard = slot().lock().expect("runtime slot");
        if let Some(mr) = guard.take() {
            *PAIRING_ENGINE.lock().expect("pairing engine") = None;
            mr.engine.shutdown();
            drop(mr.rt);
        }
        ok_str(serde_json::json!({ "stopped": true }))
    }

    pub fn get_status() -> String {
        let guard = slot().lock().expect("runtime slot");
        let Some(mr) = guard.as_ref() else {
            return err_str("engine not started");
        };
        let self_id = mr.engine.device_id();
        let snap = mr.engine.circle_snapshot();
        let prof = mr.engine.local_profile();
        let presence = mr.rt.block_on(ffi_presence(&mr.engine));
        let peers = serde_json::to_value(&presence.peers).unwrap_or_else(|_| serde_json::json!([]));

        ok_str(serde_json::json!({
            "device_id": self_id.to_hex(),
            "device_name": prof.device_name,
            "platform": prof.platform.display_name(),
            "app_version": env!("CARGO_PKG_VERSION"),
            "circle_id": snap.as_ref().map(|s| s.latest_epoch.body.circle_id.to_hex()),
            "circle_epoch": snap.as_ref().map(|s| s.latest_epoch.body.epoch).unwrap_or(0),
            "quic_addr": mr.engine.local_quic_addr().to_string(),
            "iroh_node_id": mr.engine.iroh_node_id(),
            "peers": peers,
            "nearby_unpaired": presence.nearby_unpaired,
            "nearby_pairing": mr.engine.nearby_pairing_prompt(),
        }))
    }

    pub fn get_clipboard_download_policy() -> String {
        let guard = PAIRING_ENGINE.lock().expect("pairing engine");
        match guard.as_ref().and_then(Weak::upgrade) {
            Some(engine) => ok_str(engine.clipboard_download_policy()),
            None => err_str("engine not started"),
        }
    }

    pub fn set_clipboard_download_policy(mode: String, limit_bytes: u64, apply_to_circle: bool) -> String {
        let mode = match mode.as_str() {
            "off" => ClipboardDownloadMode::Off,
            "text_only" => ClipboardDownloadMode::TextOnly,
            "size_limit" => ClipboardDownloadMode::SizeLimit,
            _ => return err_str("invalid clipboard download mode"),
        };
        let guard = PAIRING_ENGINE.lock().expect("pairing engine");
        let Some(engine) = guard.as_ref().and_then(Weak::upgrade) else {
            return err_str("engine not started");
        };
        match engine.set_clipboard_download_policy(ClipboardDownloadPolicy { mode, limit_bytes }, apply_to_circle) {
            Ok(state) => ok_str(state),
            Err(error) => err_str(error.to_string()),
        }
    }

    pub fn keep_clipboard_item_offline(id: String) -> String {
        let Ok(id) = Uuid::parse_str(&id) else { return err_str("invalid clipboard item ID"); };
        let (send, recv) = tokio::sync::oneshot::channel();
        {
            let guard = slot().lock().expect("runtime slot");
            let Some(mr) = guard.as_ref() else { return err_str("engine not started"); };
            let engine = mr.engine.clone();
            mr.rt.spawn(async move {
                let _ = send.send(engine.keep_clipboard_item_offline(id).await);
            });
        }
        match recv.blocking_recv() {
            Ok(Ok(())) => ok_str(serde_json::json!({ "kept_offline": true })),
            Ok(Err(error)) => err_str(error.to_string()),
            Err(_) => err_str("clipboard download interrupted"),
        }
    }

    pub(super) fn clipboard_delivery_status(id: String) -> String {
        let Ok(id) = Uuid::parse_str(&id) else { return err_str("invalid clipboard item ID"); };
        let guard = PAIRING_ENGINE.lock().expect("pairing engine");
        let Some(engine) = guard.as_ref().and_then(Weak::upgrade) else {
            return err_str("engine not started");
        };
        match engine.clipboard_delivery_acks(id) {
            Ok(peers) => ok_str(serde_json::json!({
                "acknowledged_device_ids": peers.iter().map(|peer| peer.to_hex()).collect::<Vec<_>>()
            })),
            Err(error) => err_str(error.to_string()),
        }
    }

    pub(super) fn rebase_ios_clipboard_paths(legacy: PathBuf, shared: PathBuf) -> String {
        if !legacy.is_absolute() || !shared.is_absolute() {
            return err_str("invalid clipboard profile path");
        }
        let runtime = slot().lock().expect("runtime slot");
        if runtime.is_some() {
            return err_str("stop UniSync before migrating clipboard paths");
        }
        let database = shared.join("unisync.db");
        if !database.is_file() {
            return ok_str(serde_json::json!({ "rebased": 0 }));
        }
        let identity = shared.join("identity.vault");
        if !identity.is_file() {
            return err_str("migrated clipboard identity is missing");
        }
        let result = (|| -> Result<usize, unisync_core::EngineError> {
            let identity = unisync_core::PlatformSecretVault::new(identity).load_or_create_identity()?;
            let storage = unisync_core::Storage::open(database, identity.db_master_key())?;
            Ok(storage.rebase_clipboard_profile_paths(&legacy, &shared)?)
        })();
        match result {
            Ok(count) => ok_str(serde_json::json!({ "rebased": count })),
            Err(error) => err_str(error.to_string()),
        }
    }

    /// Wakes the engine supervisor after the app returns to the foreground.
    /// Sleep gaps on macOS and Windows are handled inside the engine.
    pub fn refresh_connectivity() -> String {
        let guard = slot().lock().expect("runtime slot");
        let Some(mr) = guard.as_ref() else {
            return err_str("engine not started");
        };
        mr.engine.refresh_connectivity();
        ok_str(serde_json::json!({ "refreshed": true }))
    }

    pub fn search_items(query: Option<String>, pinned_only: bool, limit: u32) -> String {
        let guard = slot().lock().expect("runtime slot");
        let Some(mr) = guard.as_ref() else {
            return err_str("engine not started");
        };
        match mr.engine.search(&SearchFilter {
            query,
            pinned_only,
            limit,
            ..Default::default()
        }) {
            Ok(items) => {
                let list: Vec<serde_json::Value> = items
                    .iter()
                    .map(|r| record_to_json(&mr.engine, r))
                    .collect();
                ok_str(list)
            }
            Err(e) => err_str(e.to_string()),
        }
    }

    pub fn capture_text(
        text: String,
        html: Option<String>,
        source_app: Option<String>,
        is_sensitive: bool,
    ) -> String {
        capture_text_representations(text, html, None, source_app, is_sensitive, Vec::new())
    }

    pub(super) fn capture_text_representations(
        text: String,
        html: Option<String>,
        rtf: Option<Vec<u8>>,
        source_app: Option<String>,
        is_sensitive: bool,
        advertised_formats: Vec<String>,
    ) -> String {
        let guard = slot().lock().expect("runtime slot");
        let Some(mr) = guard.as_ref() else {
            return err_str("engine not started");
        };
        let eng = mr.engine.clone();
        let probe = ClipboardProbe {
            platform: Some(mr.engine.local_profile().platform),
            android_is_sensitive: is_sensitive,
            source_app_name: source_app,
            advertised_formats,
            ..Default::default()
        };
        match mr
            .rt
            .block_on(async move { eng.capture_local_text(text, html, rtf, &probe).await })
        {
            Ok(Some(rec)) => ok_str(record_to_json(&mr.engine, &rec)),
            Ok(None) => ok_str(serde_json::json!({ "suppressed": true })),
            Err(e) => err_str(e.to_string()),
        }
    }

    pub fn capture_image(bytes: Vec<u8>, mime_type: String, source_app: Option<String>) -> String {
        capture_image_representations(bytes, mime_type, source_app, None, Vec::new())
    }

    pub(super) fn capture_image_representations(
        bytes: Vec<u8>,
        mime_type: String,
        source_app: Option<String>,
        thumbnail: Option<Vec<u8>>,
        advertised_formats: Vec<String>,
    ) -> String {
        let guard = slot().lock().expect("runtime slot");
        let Some(mr) = guard.as_ref() else {
            return err_str("engine not started");
        };
        let eng = mr.engine.clone();
        let probe = ClipboardProbe {
            platform: Some(mr.engine.local_profile().platform),
            source_app_name: source_app,
            advertised_formats,
            ..Default::default()
        };
        match mr.rt.block_on(async move {
            eng.capture_local_image(bytes, mime_type, None, None, thumbnail, &probe)
                .await
        }) {
            Ok(Some(rec)) => ok_str(record_to_json(&mr.engine, &rec)),
            Ok(None) => ok_str(serde_json::json!({ "suppressed": true })),
            Err(e) => err_str(e.to_string()),
        }
    }

    pub fn capture_file(path: String, source_app: Option<String>) -> String {
        capture_files(vec![PathBuf::from(path)], source_app, false)
    }

    pub(super) fn capture_files(
        paths: Vec<PathBuf>,
        source_app: Option<String>,
        report_retained: bool,
    ) -> String {
        capture_files_with_formats(paths, source_app, report_retained, Vec::new())
    }

    pub(super) fn capture_files_with_formats(
        paths: Vec<PathBuf>,
        source_app: Option<String>,
        report_retained: bool,
        advertised_formats: Vec<String>,
    ) -> String {
        let guard = slot().lock().expect("runtime slot");
        let Some(mr) = guard.as_ref() else {
            return err_str("engine not started");
        };
        let eng = mr.engine.clone();
        let probe = ClipboardProbe {
            platform: Some(mr.engine.local_profile().platform),
            source_app_name: source_app,
            advertised_formats,
            ..Default::default()
        };
        let mut retained = Vec::new();
        if report_retained {
            let threshold = eng.blob_store().ref_threshold();
            retained.extend(
                paths
                    .iter()
                    .filter(|path| path.metadata().is_ok_and(|meta| meta.len() > threshold))
                    .cloned(),
            );
        }
        match mr.rt.block_on(eng.capture_local_files(paths, &probe)) {
            Ok(Some(rec)) => {
                let mut result = record_to_json(&mr.engine, &rec);
                if report_retained {
                    result["retained_paths"] = serde_json::json!(retained);
                }
                ok_str(result)
            }
            Ok(None) => ok_str(serde_json::json!({ "suppressed": true })),
            Err(e) => err_str(e.to_string()),
        }
    }

    pub(super) fn cleanup_ios_clipboard_imports() -> String {
        let guard = slot().lock().expect("runtime slot");
        let Some(mr) = guard.as_ref() else {
            return err_str("engine not started");
        };
        let Some(root) = &mr.ios_clipboard_imports else {
            return err_str("no iOS clipboard import directory");
        };
        let root = match root.canonicalize() {
            Ok(path) => path,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return ok_str(0),
            Err(error) => return err_str(error.to_string()),
        };
        let entries = match std::fs::read_dir(&root) {
            Ok(entries) => entries,
            Err(error) => return err_str(error.to_string()),
        };
        // Import directories contain only app-owned copies. Large files can still
        // be serving other devices from these paths, including pinned or deleted records.
        match mr.engine.storage().with_local_source_paths(|referenced| {
            entries
                .filter_map(Result::ok)
                .filter(|entry| {
                    if !entry.file_type().is_ok_and(|ty| ty.is_dir())
                        || !entry
                            .file_name()
                            .to_str()
                            .is_some_and(|name| Uuid::parse_str(name).is_ok())
                    {
                        return false;
                    }
                    let path = entry.path();
                    !referenced.iter().any(|source| source.starts_with(&path))
                        && std::fs::remove_dir_all(path).is_ok()
                })
                .count()
        }) {
            Ok(removed) => ok_str(removed),
            Err(error) => err_str(error.to_string()),
        }
    }

    #[cfg(any(target_os = "android", test))]
    pub(super) fn cleanup_android_clipboard_imports() -> String {
        use std::fs;

        // Serialise with JNI capture and materialisation. Kotlin also holds its capture
        // lock so no URI is still being staged outside the engine.
        let guard = slot().lock().expect("runtime slot");
        let Some(mr) = guard.as_ref() else {
            return err_str("engine not started");
        };
        let Some(path) = &mr.clipboard_imports else {
            return err_str("no Android clipboard import directory");
        };
        let root = match fs::symlink_metadata(path) {
            Ok(meta) if meta.is_dir() => match path.canonicalize() {
                Ok(root) => root,
                Err(error) => return err_str(error.to_string()),
            },
            Ok(_) => return err_str("Android clipboard import root is not a directory"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return ok_str(0),
            Err(error) => return err_str(error.to_string()),
        };
        let entries = match fs::read_dir(&root) {
            Ok(entries) => entries,
            Err(error) => return err_str(error.to_string()),
        };
        let stages: Vec<_> = entries
            .filter_map(Result::ok)
            .filter(|entry| {
                entry.file_type().is_ok_and(|ty| ty.is_dir())
                    && entry.file_name().to_str().is_some_and(|name| {
                        name.strip_prefix("capture-").is_some_and(|id| {
                            !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit())
                        })
                    })
            })
            .map(|entry| entry.path())
            .collect();

        // A GC transaction must commit before its former sources become eligible.
        // Keep both source tables locked through unlink, including tombstones.
        match mr.engine.storage().with_local_source_paths(|referenced| {
            let mut removed = 0;
            for stage in stages {
                let Ok(files) = fs::read_dir(&stage) else { continue };
                for file in files.filter_map(Result::ok) {
                    let path = file.path();
                    if file.file_type().is_ok_and(|ty| ty.is_file())
                        && !referenced.contains(&path)
                        && fs::remove_file(path).is_ok()
                    {
                        removed += 1;
                    }
                }
                let _ = fs::remove_dir(&stage);
            }
            removed
        }) {
            Ok(removed) => ok_str(removed),
            Err(error) => err_str(error.to_string()),
        }
    }

    /// Constant-RAM streaming blob pull directly to `out_path` (safe for multi-GB files on mobile).
    pub fn pull_blob_to_file(item_id: String, out_path: String) -> String {
        pull_blob(item_id, out_path, false)
    }

    pub(super) fn pull_blob(item_id: String, out_path: String, stage_files: bool) -> String {
        let guard = slot().lock().expect("runtime slot");
        let Some(mr) = guard.as_ref() else {
            return err_str("engine not started");
        };
        mr.rt.block_on(pull_item_blob(
            mr.engine.clone(),
            item_id,
            out_path,
            stage_files,
        ))
    }

    pub(super) fn materialize_ios_item(item_id: String, out_path: String) -> String {
        let result = on_runtime(move |engine| pull_item_blob(engine, item_id, out_path, true));
        result.unwrap_or_else(err_str)
    }

    async fn pull_item_blob(
        engine: Arc<UniSyncEngine>,
        item_id: String,
        out_path: String,
        stage_files: bool,
    ) -> String {
        let Ok(id) = Uuid::parse_str(&item_id) else {
            return err_str("invalid item_id");
        };
        let rec = match engine.storage().get_item(id) {
            Ok(Some(rec)) if !rec.is_deleted => rec,
            Ok(_) => return err_str("item not found"),
            Err(error) => return err_str(error.to_string()),
        };
        let Some(bref) = rec.representations.iter().find_map(|r| r.blob_ref.as_ref()) else {
            return err_str("item has no binary blob");
        };
        let hash = bref.blob_hash;
        let size = bref.total_size_bytes;
        let origin = rec.origin_device_id;
        let out_pb = PathBuf::from(&out_path);
        if (stage_files && rec.primary_type == PasteType::File)
            || bref.file_manifest.len() > 1
            || bref.file_manifest.first().is_some_and(|e| e.is_dir)
        {
            return match engine.stage_file_bundle(&rec, &out_pb).await {
                Ok(paths) => ok_str(
                    serde_json::json!({"path": paths.first().and_then(|p| p.parent()), "paths": paths, "bytes": size}),
                ),
                Err(e) => err_str(e.to_string()),
            };
        }
        match engine
            .pull_remote_blob_to_path(id, hash, size, Some(origin), out_pb)
            .await
        {
            Ok(saved) => {
                if stage_files {
                    if let Err(e) = engine
                        .storage()
                        .remember_components(id, &[(hash, saved.clone())])
                    {
                        return err_str(e.to_string());
                    }
                }
                ok_str(serde_json::json!({"path": saved.to_string_lossy(), "bytes": size}))
            }
            Err(e) => err_str(e.to_string()),
        }
    }

    pub(super) fn item_text(item_id: &str) -> String {
        let guard = slot().lock().expect("runtime slot");
        let Some(mr) = guard.as_ref() else {
            return err_str("engine not started");
        };
        let Ok(id) = Uuid::parse_str(item_id) else {
            return err_str("invalid item_id");
        };
        let rec = match mr.engine.storage().get_item(id) {
            Ok(Some(rec)) if !rec.is_deleted => rec,
            Ok(_) => return err_str("item not found"),
            Err(error) => return err_str(error.to_string()),
        };
        let inline = |kind| {
            rec.representations
                .iter()
                .find(|rep| rep.rep_type == kind)
                .and_then(|rep| rep.inline_data.as_deref())
        };
        let plain = [PasteType::Text, PasteType::Url, PasteType::Color]
            .into_iter()
            .find_map(|kind| std::str::from_utf8(inline(kind)?).ok());
        let html = inline(PasteType::Html).and_then(|bytes| std::str::from_utf8(bytes).ok());
        let rtf = inline(PasteType::Rtf).map(|bytes| B64.encode(bytes));
        if plain.is_none() && html.is_none() && rtf.is_none() {
            return err_str("item has no text representation");
        }
        ok_str(serde_json::json!({ "text": plain, "html": html, "rtf_b64": rtf }))
    }

    // -------------------------------------------------------------------------
    // Unlimited-Size Direct File Transfer (SendAnywhere / LocalSend)
    // -------------------------------------------------------------------------

    pub fn send_files(peer_id_hex: String, paths_json: String, note: Option<String>) -> String {
        let guard = slot().lock().expect("runtime slot");
        let Some(mr) = guard.as_ref() else {
            return err_str("engine not started");
        };
        let Ok(peer_id) = DeviceId::from_hex(peer_id_hex.trim()) else {
            return err_str("invalid peer device_id");
        };
        let paths: Vec<String> = match serde_json::from_str(&paths_json) {
            Ok(v) => v,
            Err(e) => return err_str(format!("invalid paths json: {e}")),
        };
        let pbs: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
        let eng = mr.engine.clone();
        match mr.rt.block_on(async move {
            eng.ensure_connected(peer_id).await?;
            eng.send_files_to_peer(peer_id, pbs, note).await
        }) {
            Ok(snap) => ok_str(transfer_to_json(&snap)),
            Err(e) => err_str(e.to_string()),
        }
    }

    pub fn list_transfers() -> String {
        let guard = slot().lock().expect("runtime slot");
        let Some(mr) = guard.as_ref() else {
            return err_str("engine not started");
        };
        let list: Vec<serde_json::Value> = mr
            .engine
            .list_transfers()
            .iter()
            .map(transfer_to_json)
            .collect();
        ok_str(list)
    }

    pub fn accept_transfer(transfer_id: String, save_dir: Option<String>) -> String {
        let guard = slot().lock().expect("runtime slot");
        let Some(mr) = guard.as_ref() else {
            return err_str("engine not started");
        };
        let Ok(id) = Uuid::parse_str(transfer_id.trim()) else {
            return err_str("invalid transfer_id");
        };
        let dir = save_dir.filter(|s| !s.trim().is_empty()).map(PathBuf::from);
        let eng = mr.engine.clone();
        match mr
            .rt
            .block_on(async move { eng.accept_transfer(id, dir).await })
        {
            Ok(snap) => ok_str(transfer_to_json(&snap)),
            Err(e) => err_str(e.to_string()),
        }
    }

    pub fn decline_transfer(transfer_id: String, reason: Option<String>) -> String {
        let guard = slot().lock().expect("runtime slot");
        let Some(mr) = guard.as_ref() else {
            return err_str("engine not started");
        };
        let Ok(id) = Uuid::parse_str(transfer_id.trim()) else {
            return err_str("invalid transfer_id");
        };
        let eng = mr.engine.clone();
        match mr
            .rt
            .block_on(async move { eng.decline_transfer(id, reason).await })
        {
            Ok(()) => ok_str(serde_json::json!({ "declined": true })),
            Err(e) => err_str(e.to_string()),
        }
    }

    pub fn cancel_transfer(transfer_id: String, reason: Option<String>) -> String {
        let guard = slot().lock().expect("runtime slot");
        let Some(mr) = guard.as_ref() else {
            return err_str("engine not started");
        };
        let Ok(id) = Uuid::parse_str(transfer_id.trim()) else {
            return err_str("invalid transfer_id");
        };
        let eng = mr.engine.clone();
        match mr
            .rt
            .block_on(async move { eng.cancel_transfer(id, reason).await })
        {
            Ok(()) => ok_str(serde_json::json!({ "cancelled": true })),
            Err(e) => err_str(e.to_string()),
        }
    }

    pub fn configure_transfers(auto_accept: bool, download_dir: Option<String>) -> String {
        let guard = slot().lock().expect("runtime slot");
        let Some(mr) = guard.as_ref() else {
            return err_str("engine not started");
        };
        let dir = download_dir
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from);
        mr.engine.set_transfer_config(auto_accept, dir);
        ok_str(serde_json::json!({ "updated": true }))
    }

    // -------------------------------------------------------------------------
    // Sparkle 2.0 Appcast Ed25519 Self-Update Check & Verified Download
    // -------------------------------------------------------------------------

    pub fn check_for_updates(os: String, arch: String, feed_url: Option<String>) -> String {
        let url = feed_url
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_SPARKLE_FEED_URL.to_string());
        let target = UpdateTarget::for_platform(os, arch);
        let current = env!("CARGO_PKG_VERSION");
        let pub_key = pinned_sparkle_public_key();

        let fut = async move { check_sparkle_appcast(&url, current, &target, pub_key).await };
        let res = {
            let guard = slot().lock().expect("runtime slot");
            if let Some(mr) = guard.as_ref() {
                mr.rt.block_on(fut)
            } else {
                match Runtime::new() {
                    Ok(rt) => rt.block_on(fut),
                    Err(e) => return err_str(e.to_string()),
                }
            }
        };
        match res {
            Ok(info) => ok_str(info),
            Err(e) => err_str(e.to_string()),
        }
    }

    pub fn download_verified_update(
        os: String,
        arch: String,
        feed_url: Option<String>,
        dest_dir: String,
    ) -> String {
        let Some(pub_key) = pinned_sparkle_public_key() else {
            return err_str(
                "This dev build has no pinned Sparkle Ed25519 key (SUPublicEDKey); download from GitHub Releases",
            );
        };
        let url = feed_url
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_SPARKLE_FEED_URL.to_string());
        let target = UpdateTarget::for_platform(os, arch);
        let current = env!("CARGO_PKG_VERSION");
        let dest = PathBuf::from(dest_dir);

        let fut = async move {
            let check = check_sparkle_appcast(&url, current, &target, Some(pub_key)).await?;
            download_and_verify_update(&check, pub_key, &dest, |_, _| {}).await
        };
        let res = {
            let guard = slot().lock().expect("runtime slot");
            if let Some(mr) = guard.as_ref() {
                mr.rt.block_on(fut)
            } else {
                match Runtime::new() {
                    Ok(rt) => rt.block_on(fut),
                    Err(e) => return err_str(e.to_string()),
                }
            }
        };
        match res {
            Ok(dl) => ok_str(dl),
            Err(e) => err_str(e.to_string()),
        }
    }

    // -------------------------------------------------------------------------
    // Pairing, Mutations & Relay
    // -------------------------------------------------------------------------

    #[cfg(target_os = "android")]
    pub fn start_pairing(qr_mode: bool) -> String {
        let guard = PAIRING_ENGINE.lock().expect("pairing engine");
        let Some(engine) = guard.as_ref().and_then(Weak::upgrade) else {
            return err_str("engine not started");
        };
        let (mode, ttl) = if qr_mode {
            (PairingMode::QrSecret, DEFAULT_QR_PAIRING_TTL_SECS)
        } else {
            (PairingMode::Pin6, DEFAULT_PIN_PAIRING_TTL_SECS)
        };
        match engine.start_pairing_acceptor(mode, ttl) {
            Ok(o) => {
                let profile = engine.local_profile();
                let listen_addr = profile
                    .endpoints
                    .iter()
                    .min_by_key(|ep| {
                        // Prefer Wi-Fi/Ethernet when Android also advertises a cellular IP.
                        let name = ep.interface_name.as_deref().unwrap_or_default();
                        !(name.starts_with("wlan") || name.starts_with("eth"))
                    })
                    .and_then(|ep| format_socket(&ep.ip, ep.port));
                ok_str(serde_json::json!({
                    "pin6": o.pin6,
                    "qr_uri": o.qr_uri,
                    "expires_at_ms": o.expires_at_ms,
                    "listen_addr": listen_addr,
                    "iroh_node_id": profile.iroh_node_id,
                }))
            }
            Err(e) => err_str(e.to_string()),
        }
    }

    pub fn cancel_pin_pairing() {
        let guard = PAIRING_ENGINE.lock().expect("pairing engine");
        if let Some(engine) = guard.as_ref().and_then(Weak::upgrade) {
            engine.cancel_pairing_acceptor(Some(PairingMode::Pin6));
        }
    }

    pub(super) fn offer_ios_pin() -> String {
        let guard = PAIRING_ENGINE.lock().expect("pairing engine");
        let Some(engine) = guard.as_ref().and_then(Weak::upgrade) else {
            return err_str("engine not started");
        };
        let profile = engine.local_profile();
        let address = profile
            .endpoints
            .iter()
            .find_map(|ep| format_socket(&ep.ip, ep.port))
            .or(profile.iroh_node_id);
        let Some(address) = address else {
            return err_str("No pairing address is available. Check your network connection.");
        };
        match engine.start_pairing_acceptor(PairingMode::Pin6, DEFAULT_PIN_PAIRING_TTL_SECS) {
            Ok(offer) => ok_str(serde_json::json!({
                "pin": offer.pin6,
                "address": address,
                "expires_at_ms": offer.expires_at_ms,
            })),
            Err(error) => err_str(error.to_string()),
        }
    }

    pub(super) fn join_ios_pin(target: String, pin: String) -> String {
        let target = target.trim();
        if target.is_empty() || pin.len() != 6 || !pin.bytes().all(|b| b.is_ascii_digit()) {
            return err_str("Enter the invitation address and six-digit PIN.");
        }
        let target = target.to_owned();
        let result = on_runtime(move |engine| async move {
            engine.pair_with_pin_auto(&target, &pin, None).await
        });
        match result {
            Ok(Ok(peer)) => ok_str(serde_json::json!({
                "peer_name": peer.device_name,
                "peer_id": peer.device_id.to_hex(),
            })),
            Ok(Err(error)) => err_str(error.to_string()),
            Err(error) => err_str(error),
        }
    }

    // Wait on the foreign caller's thread, leaving other bridge calls available
    // while network I/O runs on Tokio.
    fn on_runtime<F, T>(make: impl FnOnce(Arc<UniSyncEngine>) -> F) -> Result<T, &'static str>
    where
        F: std::future::Future<Output = T> + Send + 'static,
        T: Send + 'static,
    {
        let receive = {
            let guard = slot().lock().expect("runtime slot");
            let Some(mr) = guard.as_ref() else {
                return Err("engine not started");
            };
            let (send, receive) = std::sync::mpsc::sync_channel(1);
            let work = make(mr.engine.clone());
            mr.rt.spawn(async move {
                let _ = send.send(work.await);
            });
            receive
        };
        receive
            .recv()
            .map_err(|_| "The native operation was interrupted.")
    }

    pub fn request_nearby_pairing(device_id: String) -> String {
        let Ok(id) = DeviceId::from_hex(&device_id) else {
            return err_str("invalid device_id");
        };
        let result = {
            let guard = slot().lock().expect("runtime slot");
            let Some(mr) = guard.as_ref() else {
                return err_str("engine not started");
            };
            let (send, receive) = std::sync::mpsc::sync_channel(1);
            let engine = mr.engine.clone();
            mr.rt.spawn(async move {
                let _ = send.send(engine.request_nearby_pairing(id).await);
            });
            receive
        };
        match result.recv() {
            Ok(Ok(peer)) => ok_str(serde_json::json!({ "peer_name": peer.device_name })),
            Ok(Err(error)) => err_str(error.to_string()),
            Err(_) => err_str("pairing request was interrupted"),
        }
    }

    pub fn respond_to_nearby_pairing(request_id: String, approve: bool) -> String {
        let Ok(id) = Uuid::parse_str(&request_id) else {
            return err_str("invalid request_id");
        };
        let guard = slot().lock().expect("runtime slot");
        let Some(mr) = guard.as_ref() else {
            return err_str("engine not started");
        };
        match mr.engine.respond_to_nearby_pairing(id, approve) {
            Ok(()) => ok_str(serde_json::json!({ "responded": true })),
            Err(error) => err_str(error.to_string()),
        }
    }

    pub fn pair_with_pin(addr: String, pin: String) -> String {
        let guard = slot().lock().expect("runtime slot");
        let Some(mr) = guard.as_ref() else {
            return err_str("engine not started");
        };
        let eng = mr.engine.clone();
        let trimmed = addr.trim().to_string();
        let res = mr.rt.block_on(async move {
            if let Ok(sock) = trimmed.parse::<SocketAddr>() {
                eng.pair_with_pin(sock, &pin).await
            } else {
                eng.pair_with_iroh_pin(&trimmed, &pin).await
            }
        });
        match res {
            Ok(peer) => ok_str(serde_json::json!({
                "peer_name": peer.device_name,
                "peer_id": peer.device_id.to_hex(),
            })),
            Err(e) => err_str(e.to_string()),
        }
    }

    pub fn pair_with_qr(uri: String) -> String {
        let guard = slot().lock().expect("runtime slot");
        let Some(mr) = guard.as_ref() else {
            return err_str("engine not started");
        };
        let eng = mr.engine.clone();
        match mr
            .rt
            .block_on(async move { eng.pair_with_qr_uri(&uri).await })
        {
            Ok(peer) => ok_str(serde_json::json!({
                "peer_name": peer.device_name,
                "peer_id": peer.device_id.to_hex(),
            })),
            Err(e) => err_str(e.to_string()),
        }
    }

    pub fn delete_item(item_id: String, local_only: bool) -> String {
        let guard = slot().lock().expect("runtime slot");
        let Some(mr) = guard.as_ref() else {
            return err_str("engine not started");
        };
        let Ok(id) = Uuid::parse_str(&item_id) else {
            return err_str("invalid uuid");
        };
        let eng = mr.engine.clone();
        match mr
            .rt
            .block_on(async move { eng.delete_item(id, local_only).await })
        {
            Ok(changed) => ok_str(serde_json::json!({ "deleted": changed })),
            Err(e) => err_str(e.to_string()),
        }
    }

    pub fn set_pinned(item_id: String, pinned: bool) -> String {
        let guard = slot().lock().expect("runtime slot");
        let Some(mr) = guard.as_ref() else {
            return err_str("engine not started");
        };
        let Ok(id) = Uuid::parse_str(&item_id) else {
            return err_str("invalid uuid");
        };
        let eng = mr.engine.clone();
        match mr
            .rt
            .block_on(async move { eng.set_pinned(id, pinned).await })
        {
            Ok(changed) => ok_str(serde_json::json!({ "pinned": pinned, "changed": changed })),
            Err(e) => err_str(e.to_string()),
        }
    }

    pub fn revoke_device(device_id: String, reason: String) -> String {
        let guard = slot().lock().expect("runtime slot");
        let Some(mr) = guard.as_ref() else {
            return err_str("engine not started");
        };
        let Ok(id) = DeviceId::from_hex(&device_id) else {
            return err_str("invalid device_id");
        };
        let eng = mr.engine.clone();
        match mr
            .rt
            .block_on(async move { eng.revoke_device(id, reason).await })
        {
            Ok(()) => ok_str(serde_json::json!({ "revoked": device_id })),
            Err(e) => err_str(e.to_string()),
        }
    }

    pub fn configure_relay(url: Option<String>, token: Option<String>) -> String {
        let guard = slot().lock().expect("runtime slot");
        let Some(mr) = guard.as_ref() else {
            return err_str("engine not started");
        };
        mr.engine.configure_relay(url, token);
        ok_str(serde_json::json!({ "updated": true }))
    }

    pub fn is_file_item(item_id: &str) -> bool {
        let guard = slot().lock().expect("runtime slot");
        let Some(mr) = guard.as_ref() else {
            return false;
        };
        Uuid::parse_str(item_id)
            .ok()
            .and_then(|id| mr.engine.storage().get_item(id).ok().flatten())
            .map(|r| r.primary_type == PasteType::File)
            .unwrap_or(false)
    }
}

// -----------------------------------------------------------------------------
// C-ABI Exports (used by iOS Swift XCFramework and any native FFI consumer)
// -----------------------------------------------------------------------------

fn into_c_string(s: String) -> *mut c_char {
    CString::new(s)
        .unwrap_or_else(|_| CString::new(r#"{"ok":false,"error":"nul byte"}"#).unwrap())
        .into_raw()
}

unsafe fn from_c_str(ptr: *const c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    CStr::from_ptr(ptr).to_str().ok().map(|s| s.to_string())
}

#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_free_string(ptr: *mut c_char) {
    if !ptr.is_null() {
        let _ = CString::from_raw(ptr);
    }
}

#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_start_engine(
    data_dir: *const c_char,
    device_name: *const c_char,
) -> *mut c_char {
    unisync_ffi_start_ios(data_dir, device_name, 0)
}

#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_start_ios(
    data_dir: *const c_char,
    device_name: *const c_char,
    port: u16,
) -> *mut c_char {
    unisync_ffi_start_ios_with_events(data_dir, device_name, port, None)
}

#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_start_ios_with_events(
    data_dir: *const c_char,
    device_name: *const c_char,
    port: u16,
    callback: Option<IosEventCallback>,
) -> *mut c_char {
    let dir = from_c_str(data_dir).unwrap_or_default();
    let name = from_c_str(device_name).unwrap_or_else(|| "iPhone".into());
    into_c_string(core_bridge::start_engine_with_events(
        dir,
        name,
        PlatformKind::Ios,
        port,
        None,
        None,
        callback,
    ))
}

#[no_mangle]
pub extern "C" fn unisync_ffi_stop_engine() -> *mut c_char {
    into_c_string(core_bridge::stop_engine())
}

#[no_mangle]
pub extern "C" fn unisync_ffi_get_status() -> *mut c_char {
    into_c_string(core_bridge::get_status())
}

#[no_mangle]
pub extern "C" fn unisync_ios_get_clipboard_download_policy() -> *mut c_char {
    into_c_string(core_bridge::get_clipboard_download_policy())
}

#[no_mangle]
pub unsafe extern "C" fn unisync_ios_set_clipboard_download_policy(
    mode: *const c_char,
    limit_bytes: u64,
    apply_to_circle: bool,
) -> *mut c_char {
    into_c_string(core_bridge::set_clipboard_download_policy(
        from_c_str(mode).unwrap_or_default(), limit_bytes, apply_to_circle,
    ))
}

#[no_mangle]
pub unsafe extern "C" fn unisync_ios_keep_clipboard_item_offline(id: *const c_char) -> *mut c_char {
    into_c_string(core_bridge::keep_clipboard_item_offline(from_c_str(id).unwrap_or_default()))
}

#[no_mangle]
pub unsafe extern "C" fn unisync_ios_clipboard_delivery_status(id: *const c_char) -> *mut c_char {
    into_c_string(core_bridge::clipboard_delivery_status(from_c_str(id).unwrap_or_default()))
}

#[no_mangle]
pub unsafe extern "C" fn unisync_ios_rebase_clipboard_paths(
    legacy_path: *const c_char,
    shared_path: *const c_char,
) -> *mut c_char {
    into_c_string(core_bridge::rebase_ios_clipboard_paths(
        PathBuf::from(from_c_str(legacy_path).unwrap_or_default()),
        PathBuf::from(from_c_str(shared_path).unwrap_or_default()),
    ))
}

#[no_mangle]
pub extern "C" fn unisync_ffi_refresh_connectivity() -> *mut c_char {
    into_c_string(core_bridge::refresh_connectivity())
}

#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_search_items(
    query: *const c_char,
    pinned_only: bool,
    limit: u32,
) -> *mut c_char {
    into_c_string(core_bridge::search_items(
        from_c_str(query),
        pinned_only,
        limit,
    ))
}

#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_search(
    query: *const c_char,
    pinned_only: bool,
    limit: u32,
) -> *mut c_char {
    unisync_ffi_search_items(query, pinned_only, limit)
}

#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_capture_text(
    text: *const c_char,
    html: *const c_char,
    source_app: *const c_char,
) -> *mut c_char {
    let txt = from_c_str(text).unwrap_or_default();
    into_c_string(core_bridge::capture_text(
        txt,
        from_c_str(html),
        from_c_str(source_app),
        false,
    ))
}

#[derive(Deserialize)]
struct IosTextInput {
    text: String,
    html: Option<String>,
    rtf: Option<String>,
    formats: Vec<String>,
}

#[derive(Deserialize)]
struct IosImageInput {
    mime_type: String,
    thumbnail: Option<String>,
    formats: Vec<String>,
}

#[derive(Deserialize)]
struct IosFilesInput {
    paths: Vec<PathBuf>,
    formats: Vec<String>,
}

fn from_c_json<T: serde::de::DeserializeOwned>(input: Option<String>) -> Result<T, String> {
    serde_json::from_str(input.as_deref().unwrap_or_default())
        .map_err(|error| format!("Invalid clipboard metadata: {error}"))
}

#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_capture_ios_text(input_json: *const c_char) -> *mut c_char {
    let input: IosTextInput = match from_c_json(from_c_str(input_json)) {
        Ok(input) => input,
        Err(error) => return into_c_string(err_str(error)),
    };
    let rtf = match input.rtf.map(|rtf| B64.decode(rtf)).transpose() {
        Ok(rtf) => rtf,
        Err(_) => return into_c_string(err_str("Invalid rich text representation.")),
    };
    into_c_string(core_bridge::capture_text_representations(
        input.text,
        input.html,
        rtf,
        Some("iOS".into()),
        false,
        input.formats,
    ))
}

#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_capture_ios_image(
    bytes: *const u8,
    size: usize,
    input_json: *const c_char,
) -> *mut c_char {
    if bytes.is_null() || size == 0 || size > isize::MAX as usize {
        return into_c_string(err_str("Invalid image bytes."));
    }
    let input: IosImageInput = match from_c_json(from_c_str(input_json)) {
        Ok(input) => input,
        Err(error) => return into_c_string(err_str(error)),
    };
    let thumbnail = match input.thumbnail.map(|value| B64.decode(value)).transpose() {
        Ok(thumbnail) => thumbnail,
        Err(_) => return into_c_string(err_str("Invalid thumbnail.")),
    };
    into_c_string(core_bridge::capture_image_representations(
        std::slice::from_raw_parts(bytes, size).to_vec(),
        input.mime_type,
        Some("iOS".into()),
        thumbnail,
        input.formats,
    ))
}

#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_capture_ios_files(input_json: *const c_char) -> *mut c_char {
    let input: IosFilesInput = match from_c_json(from_c_str(input_json)) {
        Ok(input) => input,
        Err(error) => return into_c_string(err_str(error)),
    };
    into_c_string(core_bridge::capture_files_with_formats(
        input.paths,
        Some("iOS".into()),
        false,
        input.formats,
    ))
}

#[no_mangle]
pub extern "C" fn unisync_ffi_cleanup_ios_clipboard_imports() -> *mut c_char {
    into_c_string(core_bridge::cleanup_ios_clipboard_imports())
}

#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_item_text(item_id: *const c_char) -> *mut c_char {
    into_c_string(core_bridge::item_text(
        &from_c_str(item_id).unwrap_or_default(),
    ))
}

/// For file records, out_path is a staging directory; for images it is a file.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_materialize_item(
    item_id: *const c_char,
    out_path: *const c_char,
) -> *mut c_char {
    into_c_string(core_bridge::materialize_ios_item(
        from_c_str(item_id).unwrap_or_default(),
        from_c_str(out_path).unwrap_or_default(),
    ))
}

#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_set_pinned(
    item_id: *const c_char,
    pinned: bool,
) -> *mut c_char {
    into_c_string(core_bridge::set_pinned(
        from_c_str(item_id).unwrap_or_default(),
        pinned,
    ))
}

#[no_mangle]
pub extern "C" fn unisync_ffi_offer_ios_pin() -> *mut c_char {
    into_c_string(core_bridge::offer_ios_pin())
}

#[no_mangle]
pub extern "C" fn unisync_ffi_cancel_ios_pin() {
    core_bridge::cancel_pin_pairing();
}

#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_join_ios_pin(
    address: *const c_char,
    pin: *const c_char,
) -> *mut c_char {
    into_c_string(core_bridge::join_ios_pin(
        from_c_str(address).unwrap_or_default(),
        from_c_str(pin).unwrap_or_default(),
    ))
}

#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_pair_with_qr(uri: *const c_char) -> *mut c_char {
    into_c_string(core_bridge::pair_with_qr(
        from_c_str(uri).unwrap_or_default(),
    ))
}

#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_request_nearby_pairing(device_id: *const c_char) -> *mut c_char {
    into_c_string(core_bridge::request_nearby_pairing(from_c_str(device_id).unwrap_or_default()))
}

#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_respond_to_nearby_pairing(
    request_id: *const c_char,
    approve: bool,
) -> *mut c_char {
    into_c_string(core_bridge::respond_to_nearby_pairing(
        from_c_str(request_id).unwrap_or_default(),
        approve,
    ))
}

#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_send_files(
    peer_id: *const c_char,
    paths_json: *const c_char,
    note: *const c_char,
) -> *mut c_char {
    into_c_string(core_bridge::send_files(
        from_c_str(peer_id).unwrap_or_default(),
        from_c_str(paths_json).unwrap_or_else(|| "[]".into()),
        from_c_str(note),
    ))
}

#[no_mangle]
pub extern "C" fn unisync_ffi_list_transfers() -> *mut c_char {
    into_c_string(core_bridge::list_transfers())
}

#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_accept_transfer(
    transfer_id: *const c_char,
    save_dir: *const c_char,
) -> *mut c_char {
    into_c_string(core_bridge::accept_transfer(
        from_c_str(transfer_id).unwrap_or_default(),
        from_c_str(save_dir),
    ))
}

#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_decline_transfer(
    transfer_id: *const c_char,
    reason: *const c_char,
) -> *mut c_char {
    into_c_string(core_bridge::decline_transfer(
        from_c_str(transfer_id).unwrap_or_default(),
        from_c_str(reason),
    ))
}

#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_cancel_transfer(
    transfer_id: *const c_char,
    reason: *const c_char,
) -> *mut c_char {
    into_c_string(core_bridge::cancel_transfer(
        from_c_str(transfer_id).unwrap_or_default(),
        from_c_str(reason),
    ))
}

#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_configure_transfers(
    auto_accept: bool,
    download_dir: *const c_char,
) -> *mut c_char {
    into_c_string(core_bridge::configure_transfers(
        auto_accept,
        from_c_str(download_dir),
    ))
}

#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_check_for_updates(feed_url: *const c_char) -> *mut c_char {
    into_c_string(core_bridge::check_for_updates(
        "ios".into(),
        "aarch64".into(),
        from_c_str(feed_url),
    ))
}

// -----------------------------------------------------------------------------
// Android JNI Exports (`org.unisync.android.nativebridge.UniSyncBridge`)
// -----------------------------------------------------------------------------

#[cfg(target_os = "android")]
mod android_jni {
    use super::core_bridge;
    use jni::objects::{GlobalRef, JByteArray, JClass, JObject, JString, JValue};
    use jni::sys::{jboolean, jint, jlong, jstring};
    use jni::JNIEnv;
    use std::sync::Arc;
    use unisync_protocol::PlatformKind;

    fn get_str(env: &mut JNIEnv, s: JString) -> String {
        if s.is_null() {
            return String::new();
        }
        env.get_string(&s).map(|j| j.into()).unwrap_or_default()
    }

    fn get_opt_str(env: &mut JNIEnv, s: JString) -> Option<String> {
        if s.is_null() {
            return None;
        }
        let v: String = env.get_string(&s).map(|j| j.into()).unwrap_or_default();
        if v.is_empty() {
            None
        } else {
            Some(v)
        }
    }

    fn ret_str(env: &JNIEnv, s: String) -> jstring {
        env.new_string(s)
            .map(|j| j.into_raw())
            .unwrap_or(std::ptr::null_mut())
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeRestoreMigration(
        mut env: JNIEnv,
        _class: JClass,
        fd: jint,
        data_dir: JString,
        passphrase: JString,
    ) -> jstring {
        use std::os::fd::FromRawFd;
        if fd < 0 {
            return ret_str(&env, super::err_str("Cannot read the migration archive"));
        }
        // Android's ParcelFileDescriptor gives ownership to Rust via detachFd().
        let archive = unsafe { std::fs::File::from_raw_fd(fd) };
        let path = std::path::PathBuf::from(get_str(&mut env, data_dir));
        let passphrase = zeroize::Zeroizing::new(get_str(&mut env, passphrase));
        let engine = super::slot().lock().expect("runtime slot");
        if engine.is_some() {
            return ret_str(&env, super::err_str("Restore requires a fresh UniSync installation"));
        }
        let result = unisync_core::android_migration::restore_android_profile(archive, &passphrase, &path);
        let response = match result {
            Ok(_) => super::ok_str(serde_json::json!({})),
            Err(error) => super::err_str(error.to_string()),
        };
        ret_str(&env, response)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeStart(
        mut env: JNIEnv,
        _class: JClass,
        data_dir: JString,
        device_name: JString,
        port: jint,
        callback_obj: JObject,
    ) -> jstring {
        android_logger::init_once(
            android_logger::Config::default()
                .with_max_level(tracing::log::LevelFilter::Info)
                .with_tag("UniSyncRust"),
        );
        let dir = get_str(&mut env, data_dir);
        let name = get_str(&mut env, device_name);

        let (on_remote, on_change) = if !callback_obj.is_null() {
            if let (Ok(vm), Ok(gref)) = (env.get_java_vm(), env.new_global_ref(callback_obj)) {
                let vm = Arc::new(vm);
                let gref: Arc<GlobalRef> = Arc::new(gref);

                let vm1 = vm.clone();
                let g1 = gref.clone();
                let on_remote: Arc<dyn Fn(String) + Send + Sync> = Arc::new(move |json| {
                    if let Ok(mut e) = vm1.attach_current_thread() {
                        if let Ok(js) = e.new_string(&json) {
                            let _ = e.call_method(
                                g1.as_obj(),
                                "onRemotePasteReceived",
                                "(Ljava/lang/String;)V",
                                &[JValue::Object(&js)],
                            );
                        }
                    }
                });

                let vm2 = vm.clone();
                let g2 = gref.clone();
                let on_change: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
                    if let Ok(mut e) = vm2.attach_current_thread() {
                        let _ = e.call_method(g2.as_obj(), "onStateChanged", "()V", &[]);
                    }
                });
                (Some(on_remote), Some(on_change))
            } else {
                (None, None)
            }
        } else {
            (None, None)
        };

        ret_str(
            &env,
            core_bridge::start_engine(
                dir,
                name,
                PlatformKind::Android,
                port as u16,
                on_remote,
                on_change,
            ),
        )
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeStop(
        env: JNIEnv,
        _class: JClass,
    ) -> jstring {
        ret_str(&env, core_bridge::stop_engine())
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeGetStatus(
        env: JNIEnv,
        _class: JClass,
    ) -> jstring {
        ret_str(&env, core_bridge::get_status())
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeGetClipboardDownloadPolicy(
        env: JNIEnv,
        _class: JClass,
    ) -> jstring {
        ret_str(&env, core_bridge::get_clipboard_download_policy())
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeSetClipboardDownloadPolicy(
        mut env: JNIEnv,
        _class: JClass,
        mode: JString,
        limit_bytes: jlong,
        apply_to_circle: jboolean,
    ) -> jstring {
        let mode = get_str(&mut env, mode);
        let result = match u64::try_from(limit_bytes) {
            Ok(limit) => core_bridge::set_clipboard_download_policy(mode, limit, apply_to_circle != 0),
            Err(_) => super::err_str("invalid clipboard download limit"),
        };
        ret_str(&env, result)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeKeepClipboardItemOffline(
        mut env: JNIEnv,
        _class: JClass,
        id: JString,
    ) -> jstring {
        let id = get_str(&mut env, id);
        ret_str(&env, core_bridge::keep_clipboard_item_offline(id))
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeRefreshConnectivity(
        env: JNIEnv,
        _class: JClass,
    ) -> jstring {
        ret_str(&env, core_bridge::refresh_connectivity())
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeSearchItems(
        mut env: JNIEnv,
        _class: JClass,
        query: JString,
        pinned_only: jboolean,
        limit: jint,
    ) -> jstring {
        let q = get_opt_str(&mut env, query);
        ret_str(
            &env,
            core_bridge::search_items(q, pinned_only != 0, limit.max(1) as u32),
        )
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeCaptureText(
        mut env: JNIEnv,
        _class: JClass,
        text: JString,
        html: JString,
        source_app: JString,
        is_sensitive: jboolean,
    ) -> jstring {
        let t = get_str(&mut env, text);
        let h = get_opt_str(&mut env, html);
        let src = get_opt_str(&mut env, source_app);
        ret_str(
            &env,
            core_bridge::capture_text(t, h, src, is_sensitive != 0),
        )
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeCaptureImage(
        mut env: JNIEnv,
        _class: JClass,
        bytes: JByteArray,
        mime_type: JString,
        source_app: JString,
    ) -> jstring {
        let raw = env.convert_byte_array(bytes).unwrap_or_default();
        let mime = get_str(&mut env, mime_type);
        let src = get_opt_str(&mut env, source_app);
        ret_str(&env, core_bridge::capture_image(raw, mime, src))
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeCaptureFiles(
        mut env: JNIEnv,
        _class: JClass,
        paths_json: JString,
        source_app: JString,
    ) -> jstring {
        let paths_json = get_str(&mut env, paths_json);
        let src = get_opt_str(&mut env, source_app);
        let paths = match serde_json::from_str(&paths_json) {
            Ok(paths) => paths,
            Err(e) => return ret_str(&env, super::err_str(e.to_string())),
        };
        ret_str(&env, core_bridge::capture_files(paths, src, true))
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeCleanupClipboardImports(
        env: JNIEnv,
        _class: JClass,
    ) -> jstring {
        ret_str(&env, core_bridge::cleanup_android_clipboard_imports())
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativePullBlob(
        mut env: JNIEnv,
        _class: JClass,
        item_id: JString,
        out_path: JString,
    ) -> jstring {
        let id = get_str(&mut env, item_id);
        let out = get_str(&mut env, out_path);
        ret_str(&env, core_bridge::pull_blob(id, out, true))
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeSendFiles(
        mut env: JNIEnv,
        _class: JClass,
        peer_id: JString,
        paths_json: JString,
        note: JString,
    ) -> jstring {
        let pid = get_str(&mut env, peer_id);
        let pj = get_str(&mut env, paths_json);
        let n = get_opt_str(&mut env, note);
        ret_str(&env, core_bridge::send_files(pid, pj, n))
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeListTransfers(
        env: JNIEnv,
        _class: JClass,
    ) -> jstring {
        ret_str(&env, core_bridge::list_transfers())
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeAcceptTransfer(
        mut env: JNIEnv,
        _class: JClass,
        transfer_id: JString,
        save_dir: JString,
    ) -> jstring {
        let id = get_str(&mut env, transfer_id);
        let dir = get_opt_str(&mut env, save_dir);
        ret_str(&env, core_bridge::accept_transfer(id, dir))
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeDeclineTransfer(
        mut env: JNIEnv,
        _class: JClass,
        transfer_id: JString,
        reason: JString,
    ) -> jstring {
        let id = get_str(&mut env, transfer_id);
        let r = get_opt_str(&mut env, reason);
        ret_str(&env, core_bridge::decline_transfer(id, r))
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeCancelTransfer(
        mut env: JNIEnv,
        _class: JClass,
        transfer_id: JString,
        reason: JString,
    ) -> jstring {
        let id = get_str(&mut env, transfer_id);
        let r = get_opt_str(&mut env, reason);
        ret_str(&env, core_bridge::cancel_transfer(id, r))
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeConfigureTransfers(
        mut env: JNIEnv,
        _class: JClass,
        auto_accept: jboolean,
        download_dir: JString,
    ) -> jstring {
        let dir = get_opt_str(&mut env, download_dir);
        ret_str(
            &env,
            core_bridge::configure_transfers(auto_accept != 0, dir),
        )
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeCheckForUpdates(
        mut env: JNIEnv,
        _class: JClass,
        feed_url: JString,
    ) -> jstring {
        let url = get_opt_str(&mut env, feed_url);
        ret_str(
            &env,
            core_bridge::check_for_updates("android".into(), "arm64-v8a".into(), url),
        )
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeDownloadVerifiedUpdate(
        mut env: JNIEnv,
        _class: JClass,
        feed_url: JString,
        dest_dir: JString,
    ) -> jstring {
        let url = get_opt_str(&mut env, feed_url);
        let dir = get_str(&mut env, dest_dir);
        ret_str(
            &env,
            core_bridge::download_verified_update("android".into(), "arm64-v8a".into(), url, dir),
        )
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeStartPairing(
        env: JNIEnv,
        _class: JClass,
        qr_mode: jboolean,
    ) -> jstring {
        ret_str(&env, core_bridge::start_pairing(qr_mode != 0))
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeCancelPinPairing(
        _env: JNIEnv,
        _class: JClass,
    ) {
        core_bridge::cancel_pin_pairing();
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativePairWithPin(
        mut env: JNIEnv,
        _class: JClass,
        addr: JString,
        pin: JString,
    ) -> jstring {
        let a = get_str(&mut env, addr);
        let p = get_str(&mut env, pin);
        ret_str(&env, core_bridge::pair_with_pin(a, p))
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativePairWithQr(
        mut env: JNIEnv,
        _class: JClass,
        uri: JString,
    ) -> jstring {
        let u = get_str(&mut env, uri);
        ret_str(&env, core_bridge::pair_with_qr(u))
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeRequestNearbyPairing(
        mut env: JNIEnv,
        _class: JClass,
        device_id: JString,
    ) -> jstring {
        let id = get_str(&mut env, device_id);
        ret_str(&env, core_bridge::request_nearby_pairing(id))
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeRespondToNearbyPairing(
        mut env: JNIEnv,
        _class: JClass,
        request_id: JString,
        approve: jboolean,
    ) -> jstring {
        let id = get_str(&mut env, request_id);
        ret_str(&env, core_bridge::respond_to_nearby_pairing(id, approve != 0))
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeDeleteItem(
        mut env: JNIEnv,
        _class: JClass,
        item_id: JString,
        local_only: jboolean,
    ) -> jstring {
        let id = get_str(&mut env, item_id);
        ret_str(&env, core_bridge::delete_item(id, local_only != 0))
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeSetPinned(
        mut env: JNIEnv,
        _class: JClass,
        item_id: JString,
        pinned: jboolean,
    ) -> jstring {
        let id = get_str(&mut env, item_id);
        ret_str(&env, core_bridge::set_pinned(id, pinned != 0))
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeRevokeDevice(
        mut env: JNIEnv,
        _class: JClass,
        device_id: JString,
        reason: JString,
    ) -> jstring {
        let id = get_str(&mut env, device_id);
        let r = get_str(&mut env, reason);
        ret_str(&env, core_bridge::revoke_device(id, r))
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeConfigureRelay(
        mut env: JNIEnv,
        _class: JClass,
        url: JString,
        token: JString,
    ) -> jstring {
        let u = get_opt_str(&mut env, url);
        let t = get_opt_str(&mut env, token);
        ret_str(&env, core_bridge::configure_relay(u, t))
    }
}

#[cfg(test)]
mod clipboard_tests {
    use super::*;

    static FIXTURE_LOCK: Mutex<()> = Mutex::new(());
    static IOS_EVENTS: Mutex<Option<std::sync::mpsc::Sender<(u8, Option<Uuid>)>>> =
        Mutex::new(None);

    struct StopEngine;
    impl Drop for StopEngine {
        fn drop(&mut self) {
            core_bridge::stop_engine();
        }
    }

    fn data(response: String) -> serde_json::Value {
        let parsed: serde_json::Value = serde_json::from_str(&response).unwrap();
        assert_eq!(parsed["ok"], true, "{response}");
        parsed["data"].clone()
    }

    fn take(ptr: *mut c_char) -> String {
        assert!(!ptr.is_null());
        unsafe {
            let value = CStr::from_ptr(ptr).to_str().unwrap().to_owned();
            unisync_ffi_free_string(ptr);
            value
        }
    }

    extern "C" fn on_ios_event(kind: u8, id: *const c_char) {
        let id = unsafe { from_c_str(id) }.and_then(|id| id.parse().ok());
        if let Some(sender) = IOS_EVENTS.lock().unwrap().as_ref() {
            let _ = sender.send((kind, id));
        }
    }

    #[test]
    fn ios_c_abi_pairs_and_materializes_typed_clipboard_bytes() {
        let _fixture = FIXTURE_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let ios_profile = dir.path().join("ios-profile");
        let fixture_config = |profile, name: &str, platform| {
            let mut cfg = EngineConfig::default_for(profile, name.into(), platform);
            cfg.bind_addr = SocketAddr::from(([127, 0, 0, 1], 0));
            cfg.enable_mdns = false;
            cfg.enable_iroh = false;
            cfg.url_previews_enabled = false;
            cfg.local_ref_threshold_bytes = 8;
            cfg
        };
        let rt = Runtime::new().unwrap();
        let ios = rt
            .block_on(UniSyncEngine::start(fixture_config(
                ios_profile.clone(),
                "iOS fixture",
                PlatformKind::Ios,
            )))
            .unwrap();
        let peer = rt
            .block_on(UniSyncEngine::start(fixture_config(
                dir.path().join("peer"),
                "Windows fixture",
                PlatformKind::Windows,
            )))
            .unwrap();
        let imports = ios_profile.join("clipboard-imports");
        let (event_sender, events) = std::sync::mpsc::channel();
        *IOS_EVENTS.lock().unwrap() = Some(event_sender);
        forward_events(&rt, &ios, None, None, Some(on_ios_event));
        *PAIRING_ENGINE.lock().unwrap() = Some(Arc::downgrade(&ios));
        *slot().lock().unwrap() = Some(MobileRuntime {
            rt,
            engine: ios.clone(),
            ios_clipboard_imports: Some(imports.clone()),
            clipboard_imports: None,
        });
        let _stop = StopEngine;

        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        let offer = data(take(unisync_ffi_offer_ios_pin()));
        let expiration = offer["expires_at_ms"].as_u64().unwrap();
        assert!((now + 30_000..=now + 31_000).contains(&expiration));
        let pin = offer["pin"].as_str().unwrap();
        assert_eq!(pin.len(), 6);
        assert_eq!(offer["address"], ios.local_quic_addr().to_string());
        unisync_ffi_cancel_ios_pin();
        let cancelled = {
            let guard = slot().lock().unwrap();
            guard
                .as_ref()
                .unwrap()
                .rt
                .block_on(peer.pair_with_pin(ios.local_quic_addr(), pin))
        };
        assert!(cancelled.is_err(), "cancelled PIN admitted a peer");

        let peer_offer = peer.start_pairing_acceptor(PairingMode::Pin6, 30).unwrap();
        let pin = CString::new(peer_offer.pin6.unwrap()).unwrap();
        let address = CString::new(peer.local_quic_addr().to_string()).unwrap();
        let joined = data(take(unsafe {
            unisync_ffi_join_ios_pin(address.as_ptr(), pin.as_ptr())
        }));
        assert_eq!(joined["peer_id"], peer.device_id().to_hex());

        let capture_text = |text: &str, html: Option<&str>, rtf: Option<&str>, formats: &[&str]| {
            let input = CString::new(
                serde_json::json!({
                    "text": text, "html": html, "rtf": rtf, "formats": formats,
                })
                .to_string(),
            )
            .unwrap();
            data(take(unsafe {
                unisync_ffi_capture_ios_text(input.as_ptr())
            }))
        };
        let original_text = "Clipboard\0 with non-ASCII: こんにちは";
        let html = "<p>Clipboard</p>";
        let rtf = B64.encode(br"{\rtf1 Clipboard}");
        let rich = capture_text(
            original_text,
            Some(html),
            Some(&rtf),
            &["public.html", "public.rtf"],
        );
        let rich_id = CString::new(rich["id"].as_str().unwrap()).unwrap();
        let full = data(take(unsafe { unisync_ffi_item_text(rich_id.as_ptr()) }));
        assert_eq!(rich["primary_type"], "Html");
        assert_eq!(full["text"], original_text);
        assert_eq!(full["html"], html);
        assert_eq!(full["rtf_b64"], rtf);
        assert_eq!(
            capture_text("https://example.test/ios", None, None, &["public.url"])["primary_type"],
            "Url"
        );
        assert_eq!(
            capture_text("Private fixture", None, None, &["com.unisync.origin"])["suppressed"],
            true
        );

        let image = B64.decode(
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=",
        ).unwrap();
        let metadata = CString::new(
            r#"{"mime_type":"image/png","thumbnail":"AQI=","formats":["public.png"]}"#,
        )
        .unwrap();
        let saved_image = data(take(unsafe {
            unisync_ffi_capture_ios_image(image.as_ptr(), image.len(), metadata.as_ptr())
        }));
        assert_eq!(saved_image["primary_type"], "Image");
        assert_eq!(saved_image["mime_type"], "image/png");
        let image_out = dir.path().join("original.png");
        let materialize = |id: &str, path: &std::path::Path| {
            let id = CString::new(id).unwrap();
            let path = CString::new(path.to_str().unwrap()).unwrap();
            data(take(unsafe {
                unisync_ffi_materialize_item(id.as_ptr(), path.as_ptr())
            }))
        };
        materialize(saved_image["id"].as_str().unwrap(), &image_out);
        assert_eq!(std::fs::read(image_out).unwrap(), image);

        let own_stage = imports.join(Uuid::new_v4().to_string());
        std::fs::create_dir_all(&own_stage).unwrap();
        let large_path = own_stage.join("Local Notes.txt");
        let local_bytes = b"App-owned fixture bytes beyond the in-place threshold";
        std::fs::write(&large_path, local_bytes).unwrap();
        let paths = CString::new(
            serde_json::json!({
                "paths": [large_path], "formats": ["public.file-url"],
            })
            .to_string(),
        )
        .unwrap();
        let local_file = data(take(unsafe {
            unisync_ffi_capture_ios_files(paths.as_ptr())
        }));
        assert_eq!(local_file["file_name"], "Local Notes.txt");
        let abandoned = imports.join(Uuid::new_v4().to_string());
        std::fs::create_dir(&abandoned).unwrap();
        assert_eq!(data(take(unisync_ffi_cleanup_ios_clipboard_imports())), 1);
        assert_eq!(std::fs::read(&large_path).unwrap(), local_bytes);

        let readme = dir.path().join("README.md");
        let binary = dir.path().join("Fixture Data.bin");
        let markdown = b"# Exact remote bytes\r\n";
        let raw = [0, 255, 34, 13, 10, 128, 99, 7, 9];
        std::fs::write(&readme, markdown).unwrap();
        std::fs::write(&binary, raw).unwrap();
        let remote = {
            let guard = slot().lock().unwrap();
            let rt = &guard.as_ref().unwrap().rt;
            rt.block_on(peer.capture_local_files(vec![readme, binary], &ClipboardProbe::default()))
                .unwrap()
                .unwrap()
        };
        let mut saw_pair = false;
        loop {
            match events
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap()
            {
                (IOS_EVENT_PAIRING_COMPLETED, _) => saw_pair = true,
                (IOS_EVENT_REMOTE_PASTE, Some(id)) if id == remote.id => break,
                _ => {}
            }
        }
        assert!(saw_pair);
        let remote_id = remote.id.to_string();
        let files = materialize(&remote_id, &dir.path().join("files"));
        let paths = files["paths"].as_array().unwrap();
        let first = PathBuf::from(paths[0].as_str().unwrap());
        let second = PathBuf::from(paths[1].as_str().unwrap());
        assert_eq!(first.file_name().unwrap(), "README.md");
        assert_eq!(second.file_name().unwrap(), "Fixture Data.bin");
        assert_eq!(std::fs::read(first).unwrap(), markdown);
        assert_eq!(std::fs::read(second).unwrap(), raw);

        let remote_id = CString::new(remote_id).unwrap();
        let pin = data(take(unsafe {
            unisync_ffi_set_pinned(remote_id.as_ptr(), true)
        }));
        assert_eq!(pin, serde_json::json!({ "pinned": true, "changed": true }));
        let pinned = data(take(unsafe {
            unisync_ffi_search_items(std::ptr::null(), true, 20)
        }));
        assert_eq!(pinned[0]["id"], remote.id.to_string());
        peer.shutdown();
        *IOS_EVENTS.lock().unwrap() = None;
    }

    #[test]
    fn android_clipboard_keeps_types_and_stages_original_bytes() {
        let _fixture = FIXTURE_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = EngineConfig::default_for(
            dir.path().join("profile"),
            "Android fixture".into(),
            PlatformKind::Android,
        );
        cfg.bind_addr = SocketAddr::from(([127, 0, 0, 1], 0));
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;
        cfg.url_previews_enabled = false;
        cfg.local_ref_threshold_bytes = 8;
        let rt = Runtime::new().unwrap();
        let engine = rt.block_on(UniSyncEngine::start(cfg)).unwrap();
        let imports = dir.path().join("clipboard-imports");
        *slot().lock().unwrap() = Some(MobileRuntime {
            rt,
            engine: engine.clone(),
            ios_clipboard_imports: None,
            clipboard_imports: Some(imports.clone()),
        });
        let _stop = StopEngine;

        let text = data(core_bridge::capture_text(
            "Synthetic text".into(),
            Some("<b>Synthetic text</b>".into()),
            None,
            false,
        ));
        assert_eq!(text["primary_type"], "Html");
        assert_eq!(text["clipboard_html"], "<b>Synthetic text</b>");
        let link = data(core_bridge::capture_text(
            "https://example.test/synthetic".into(),
            None,
            None,
            false,
        ));
        assert_eq!(link["primary_type"], "Url");

        let png = B64
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=")
            .unwrap();
        let image = data(core_bridge::capture_image(png.clone(), "image/png".into(), None));
        assert_eq!(image["primary_type"], "Image");
        assert_eq!(image["mime_type"], "image/png");
        let image_path = dir.path().join("materialized.png");
        let image_download = data(core_bridge::pull_blob(
            image["id"].as_str().unwrap().into(),
            image_path.to_str().unwrap().into(),
            true,
        ));
        assert_eq!(image_download["path"], image_path.to_str().unwrap());
        assert_eq!(std::fs::read(image_path).unwrap(), png);

        let owned = imports.join("capture-14");
        std::fs::create_dir_all(&owned).unwrap();
        let readme = owned.join("README.md");
        let markdown = b"# Synthetic README\n";
        std::fs::write(&readme, markdown).unwrap();
        let file = data(core_bridge::capture_files(vec![readme.clone()], None, true));
        assert_eq!(file["primary_type"], "File");
        assert_eq!(file["file_name"], "README.md");
        assert_eq!(file["retained_paths"], serde_json::json!([readme]));
        let files = data(core_bridge::pull_blob(
            file["id"].as_str().unwrap().into(),
            dir.path().join("clipboard").to_str().unwrap().into(),
            true,
        ));
        let staged = PathBuf::from(files["paths"][0].as_str().unwrap());
        assert_eq!(staged.file_name().unwrap(), "README.md");
        assert_eq!(std::fs::read(staged).unwrap(), markdown);

        // Use a distinct manifest that still retains the same staged README.
        let notes = owned.join("notes.txt");
        std::fs::write(&notes, b"notes").unwrap();
        let pinned = data(core_bridge::capture_files(
            vec![readme.clone(), notes.clone()],
            None,
            true,
        ));
        assert_eq!(pinned["retained_paths"], serde_json::json!([readme]));
        // Match Android's cleanup of staged files cached by the engine.
        std::fs::remove_file(notes).unwrap();
        let pinned_id = Uuid::parse_str(pinned["id"].as_str().unwrap()).unwrap();
        let first_id = Uuid::parse_str(file["id"].as_str().unwrap()).unwrap();
        assert_ne!(first_id, pinned_id);
        data(core_bridge::set_pinned(pinned_id.to_string(), true));

        let abandoned = imports.join("capture-15");
        std::fs::create_dir(&abandoned).unwrap();
        std::fs::write(abandoned.join("partial.bin"), b"abandoned fixture").unwrap();
        let outside = dir.path().join("user");
        std::fs::create_dir(&outside).unwrap();
        let user_file = outside.join("README.md");
        std::fs::write(&user_file, b"user fixture").unwrap();
        let unrelated = imports.join("capture-user");
        std::fs::create_dir(&unrelated).unwrap();
        std::fs::write(unrelated.join("keep.bin"), b"unrelated fixture").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, imports.join("capture-16")).unwrap();

        assert_eq!(data(core_bridge::cleanup_android_clipboard_imports()), 1);
        assert!(!abandoned.exists());
        assert_eq!(std::fs::read(&readme).unwrap(), markdown);

        let gc_at = pinned["updated_ms"].as_u64().unwrap() + 60_000;
        engine.storage().run_gc(gc_at, 0, u64::MAX).unwrap();
        assert!(engine.storage().get_item(first_id).unwrap().is_none());
        let remaining = engine.storage().get_item(pinned_id).unwrap().unwrap();
        assert!(remaining.is_pinned);
        assert_eq!(data(core_bridge::cleanup_android_clipboard_imports()), 0);
        assert_eq!(std::fs::read(&readme).unwrap(), markdown);

        data(core_bridge::set_pinned(pinned_id.to_string(), false));
        engine.storage().run_gc(gc_at, 0, u64::MAX).unwrap();
        assert!(engine.storage().get_item(pinned_id).unwrap().is_none());
        assert_eq!(data(core_bridge::cleanup_android_clipboard_imports()), 1);
        assert!(!owned.exists());
        assert_eq!(std::fs::read(user_file).unwrap(), b"user fixture");
        assert!(unrelated.join("keep.bin").is_file());
    }
}
