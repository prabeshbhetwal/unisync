//! Native mobile FFI bridge for UniSync (Android JNI + iOS C-ABI).
//!
//! Exposes the full `UniSyncEngine` (SQLCipher 4, RFC 9382 SPAKE2 pairing, Signed Device Circle,
//! 4-tier E2EE transport with mDNS + Tailscale + iroh QUIC + optional offline relay,
//! lazy 1 MiB chunked file pull, and encrypted Argon2id backups) to Android Kotlin and iOS Swift.

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde::Serialize;
use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::os::raw::c_char;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use tokio::runtime::Runtime;
use unisync_core::{
    ClipboardProbe, EngineConfig, EngineEvent, SearchFilter, UniSyncEngine, DEFAULT_QUIC_PORT,
};
use unisync_protocol::{
    DeviceId, PairingMode, PasteRecord, PasteType, PlatformKind, TransportTier,
};
use uuid::Uuid;

struct MobileRuntime {
    rt: Runtime,
    engine: Arc<UniSyncEngine>,
    connected_tiers: Arc<RwLock<HashMap<DeviceId, TransportTier>>>,
}

static RUNTIME_SLOT: OnceLock<Mutex<Option<MobileRuntime>>> = OnceLock::new();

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

    let blob_ref = rec
        .representations
        .iter()
        .find_map(|r| r.blob_ref.as_ref());

    serde_json::json!({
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
        "tags": rec.tags,
        "ocr_text": rec.ocr_text,
        "total_size_bytes": rec.total_size_bytes,
        "file_name": blob_ref.and_then(|b| b.file_name.clone()),
        "thumbnail_b64": blob_ref.and_then(|b| b.thumbnail_bytes.as_ref().map(|bytes| B64.encode(bytes))),
        "blob_cached": blob_ref.map(|b| engine.blob_store().has_blob(&b.blob_hash)).unwrap_or(true),
    })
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
        let mut guard = slot().lock().expect("runtime slot");
        if guard.is_some() {
            return ok_str(serde_json::json!({ "already_running": true }));
        }

        let rt = match Runtime::new() {
            Ok(r) => r,
            Err(e) => return err_str(format!("tokio runtime failed: {e}")),
        };

        let mut cfg = EngineConfig::default_for(PathBuf::from(data_dir), device_name, platform);
        cfg.bind_addr = SocketAddr::new(
            IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            if port == 0 { DEFAULT_QUIC_PORT } else { port },
        );

        let engine = match rt.block_on(UniSyncEngine::start(cfg)) {
            Ok(e) => e,
            Err(e) => return err_str(format!("engine start failed: {e}")),
        };

        let connected_tiers = Arc::new(RwLock::new(HashMap::new()));
        let tiers_clone = connected_tiers.clone();
        let eng_clone = engine.clone();
        let mut rx = engine.subscribe();

        rt.spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(EngineEvent::RemotePasteReceived(rec)) => {
                        if let Some(cb) = &on_remote_paste {
                            cb(record_to_json(&eng_clone, &rec).to_string());
                        }
                        if let Some(cb) = &on_state_change {
                            cb();
                        }
                    }
                    Ok(EngineEvent::PeerConnected {
                        device_id, tier, ..
                    }) => {
                        tiers_clone.write().expect("tiers").insert(device_id, tier);
                        if let Some(cb) = &on_state_change {
                            cb();
                        }
                    }
                    Ok(EngineEvent::PeerDisconnected { device_id }) => {
                        tiers_clone.write().expect("tiers").remove(&device_id);
                        if let Some(cb) = &on_state_change {
                            cb();
                        }
                    }
                    Ok(_) => {
                        if let Some(cb) = &on_state_change {
                            cb();
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    Err(_) => {}
                }
            }
        });

        let info = serde_json::json!({
            "device_id": engine.device_id().to_hex(),
            "quic_addr": engine.local_quic_addr().to_string(),
            "iroh_node_id": engine.iroh_node_id(),
        });

        *guard = Some(MobileRuntime {
            rt,
            engine,
            connected_tiers,
        });
        ok_str(info)
    }

    pub fn stop_engine() -> String {
        let mut guard = slot().lock().expect("runtime slot");
        if let Some(mr) = guard.take() {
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
        let tiers = mr.connected_tiers.read().expect("tiers").clone();
        let self_id = mr.engine.device_id();
        let snap = mr.engine.circle_snapshot();
        let prof = mr.engine.local_profile();

        let peers: Vec<serde_json::Value> = mr
            .engine
            .active_members()
            .into_iter()
            .map(|m| {
                let is_self = m.device_id == self_id;
                let tier = tiers.get(&m.device_id).copied();
                serde_json::json!({
                    "device_id": m.device_id.to_hex(),
                    "device_name": m.device_name,
                    "platform": m.platform.display_name(),
                    "is_self": is_self,
                    "connected": is_self || tier.is_some(),
                    "transport_tier": tier.map(|t| format!("{t:?}")),
                })
            })
            .collect();

        ok_str(serde_json::json!({
            "device_id": self_id.to_hex(),
            "device_name": prof.device_name,
            "platform": prof.platform.display_name(),
            "circle_id": snap.as_ref().map(|s| s.latest_epoch.body.circle_id.to_hex()),
            "circle_epoch": snap.as_ref().map(|s| s.latest_epoch.body.epoch).unwrap_or(0),
            "quic_addr": mr.engine.local_quic_addr().to_string(),
            "iroh_node_id": mr.engine.iroh_node_id(),
            "peers": peers,
        }))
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
        let guard = slot().lock().expect("runtime slot");
        let Some(mr) = guard.as_ref() else {
            return err_str("engine not started");
        };
        let eng = mr.engine.clone();
        let probe = ClipboardProbe {
            platform: Some(PlatformKind::Android),
            android_is_sensitive: is_sensitive,
            source_app_name: source_app,
            ..Default::default()
        };
        match mr
            .rt
            .block_on(async move { eng.capture_local_text(text, html, None, &probe).await })
        {
            Ok(Some(rec)) => ok_str(record_to_json(&mr.engine, &rec)),
            Ok(None) => ok_str(serde_json::json!({ "suppressed": true })),
            Err(e) => err_str(e.to_string()),
        }
    }

    pub fn capture_image(bytes: Vec<u8>, mime_type: String, source_app: Option<String>) -> String {
        let guard = slot().lock().expect("runtime slot");
        let Some(mr) = guard.as_ref() else {
            return err_str("engine not started");
        };
        let eng = mr.engine.clone();
        let probe = ClipboardProbe {
            platform: Some(PlatformKind::Android),
            source_app_name: source_app,
            ..Default::default()
        };
        match mr.rt.block_on(async move {
            eng.capture_local_image(bytes, mime_type, None, None, None, &probe)
                .await
        }) {
            Ok(Some(rec)) => ok_str(record_to_json(&mr.engine, &rec)),
            Ok(None) => ok_str(serde_json::json!({ "suppressed": true })),
            Err(e) => err_str(e.to_string()),
        }
    }

    pub fn capture_file(path: String, source_app: Option<String>) -> String {
        let guard = slot().lock().expect("runtime slot");
        let Some(mr) = guard.as_ref() else {
            return err_str("engine not started");
        };
        let eng = mr.engine.clone();
        let probe = ClipboardProbe {
            platform: Some(PlatformKind::Android),
            source_app_name: source_app,
            ..Default::default()
        };
        match mr.rt.block_on(async move {
            eng.capture_local_files(vec![PathBuf::from(path)], &probe)
                .await
        }) {
            Ok(Some(rec)) => ok_str(record_to_json(&mr.engine, &rec)),
            Ok(None) => ok_str(serde_json::json!({ "suppressed": true })),
            Err(e) => err_str(e.to_string()),
        }
    }

    pub fn pull_blob_to_file(item_id: String, out_path: String) -> String {
        let guard = slot().lock().expect("runtime slot");
        let Some(mr) = guard.as_ref() else {
            return err_str("engine not started");
        };
        let Ok(id) = Uuid::parse_str(&item_id) else {
            return err_str("invalid item_id");
        };
        let Ok(Some(rec)) = mr.engine.storage().get_item(id) else {
            return err_str("item not found");
        };
        let Some(bref) = rec.representations.iter().find_map(|r| r.blob_ref.as_ref()) else {
            return err_str("item has no binary blob");
        };
        let eng = mr.engine.clone();
        let hash = bref.blob_hash;
        let size = bref.total_size_bytes;
        let origin = rec.origin_device_id;
        match mr
            .rt
            .block_on(async move { eng.pull_remote_blob(id, hash, size, Some(origin)).await })
        {
            Ok(bytes) => match std::fs::write(&out_path, &bytes) {
                Ok(()) => ok_str(serde_json::json!({ "path": out_path, "bytes": bytes.len() })),
                Err(e) => err_str(e.to_string()),
            },
            Err(e) => err_str(e.to_string()),
        }
    }

    pub fn start_pairing(qr_mode: bool) -> String {
        let guard = slot().lock().expect("runtime slot");
        let Some(mr) = guard.as_ref() else {
            return err_str("engine not started");
        };
        let mode = if qr_mode {
            PairingMode::QrSecret
        } else {
            PairingMode::Pin6
        };
        match mr.engine.start_pairing_acceptor(mode, 180) {
            Ok(o) => ok_str(serde_json::json!({
                "pin6": o.pin6,
                "qr_uri": o.qr_uri,
                "expires_at_ms": o.expires_at_ms,
                "quic_addr": mr.engine.local_quic_addr().to_string(),
                "iroh_node_id": mr.engine.iroh_node_id(),
            })),
            Err(e) => err_str(e.to_string()),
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
        match mr.rt.block_on(async move { eng.pair_with_qr_uri(&uri).await }) {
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
pub unsafe extern "C" fn unisync_ffi_start_ios(
    data_dir: *const c_char,
    device_name: *const c_char,
    port: u16,
) -> *mut c_char {
    let dir = from_c_str(data_dir).unwrap_or_default();
    let name = from_c_str(device_name).unwrap_or_else(|| "iPhone".into());
    into_c_string(core_bridge::start_engine(
        dir,
        name,
        PlatformKind::Ios,
        port,
        None,
        None,
    ))
}

#[no_mangle]
pub extern "C" fn unisync_ffi_get_status() -> *mut c_char {
    into_c_string(core_bridge::get_status())
}

#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_search(
    query: *const c_char,
    pinned_only: bool,
    limit: u32,
) -> *mut c_char {
    into_c_string(core_bridge::search_items(from_c_str(query), pinned_only, limit))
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

#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_pair_with_qr(uri: *const c_char) -> *mut c_char {
    into_c_string(core_bridge::pair_with_qr(from_c_str(uri).unwrap_or_default()))
}

// -----------------------------------------------------------------------------
// Android JNI Exports (`org.unisync.android.nativebridge.UniSyncBridge`)
// -----------------------------------------------------------------------------

#[cfg(target_os = "android")]
mod android_jni {
    use super::core_bridge;
    use jni::objects::{GlobalRef, JByteArray, JClass, JObject, JString, JValue};
    use jni::sys::{jboolean, jint, jstring};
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
        ret_str(&env, core_bridge::capture_text(t, h, src, is_sensitive != 0))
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
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeCaptureFile(
        mut env: JNIEnv,
        _class: JClass,
        path: JString,
        source_app: JString,
    ) -> jstring {
        let p = get_str(&mut env, path);
        let src = get_opt_str(&mut env, source_app);
        ret_str(&env, core_bridge::capture_file(p, src))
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
        ret_str(&env, core_bridge::pull_blob_to_file(id, out))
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
