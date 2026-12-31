//! Native mobile FFI bridge for UniSync (Android JNI + iOS C-ABI).
//!
//! Exposes `UniSyncEngine` (SQLCipher 4, RFC 9382 SPAKE2 pairing, Signed Device Circle,
//! 4-tier E2EE transport with mDNS + Tailscale + iroh QUIC + optional offline relay,
//! lazy 1 MiB chunked file pull, unlimited-size direct file/folder transfers, and
//! Sparkle 2.0 Appcast Ed25519 update checking/verification) to Android Kotlin and iOS Swift.
//!
//! FFI safety invariants:
//! - Every `extern "C"` and JNI `extern "system"` entrypoint is wrapped in `catch_unwind`
//!   so a Rust panic never unwinds across an FFI boundary.
//! - Mutex poisoning is recovered cleanly without panicking.
//! - `RUNTIME_SLOT` is NEVER held across network or disk awaits: every async bridge call
//!   spawns onto Tokio and drops `RUNTIME_SLOT` before waiting on its oneshot/channel.
//! - Android JNI event callbacks run on a dedicated OS thread off the Tokio worker pool
//!   and clear pending Java exceptions after every callback invocation.

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::os::raw::c_char;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use tokio::runtime::{Builder, Runtime};
use unisync_core::engine::{
    ReliableEngineEvent, DEFAULT_PIN_PAIRING_TTL_SECS, DEFAULT_QR_PAIRING_TTL_SECS,
};
use unisync_core::DEFAULT_QUIC_PORT;
use unisync_core::{
    check_sparkle_appcast, classify_smart_lens, detect_entities, download_and_verify_update,
    pinned_sparkle_public_key, ClipboardDownloadMode, ClipboardDownloadPolicy, ClipboardProbe,
    CryptoError, EngineConfig, EngineEvent, OtpCaptureInput, OtpConfig, PlatformSecretVault,
    SecretVault, ShelfSearchFilter, StoredSecrets, TransferSnapshot, UniSyncEngine, UpdateTarget,
    DEFAULT_SPARKLE_FEED_URL,
};
use unisync_presence::{
    assemble_presence, format_socket, DiagnosticsView, DiscoveredView, MemberView,
};
use unisync_protocol::{
    DeviceId, DeviceProfile, PairingMode, PasteRecord, PasteType, PlatformKind,
};
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

mod workspace;

/// Maximum image payload accepted across FFI in a single call (64 MiB).
const MAX_FFI_IMAGE_BYTES: usize = 64 * 1024 * 1024;
#[cfg(any(target_os = "android", test))]
const MAX_ANDROID_IMAGE_BYTES: usize = 16 * 1024 * 1024;
/// Maximum serialized secret vault payload accepted across FFI callbacks (64 KiB).
const MAX_VAULT_BYTES: usize = 64 * 1024;
/// Magic header distinguishing hardware-wrapped vault files from legacy plaintext CBOR files.
const WRAPPED_VAULT_MAGIC: &[u8; 8] = b"USKV1\0\0\0";

type RemotePasteCb = Arc<dyn Fn(String) + Send + Sync>;
type StateChangeCb = Arc<dyn Fn() + Send + Sync>;
type IosEventCallback = extern "C" fn(kind: u8, item_id: *const c_char);
type KeychainLoadCallback = unsafe extern "C" fn(out_ptr: *mut *mut u8, out_len: *mut usize) -> i32;
type KeychainSaveCallback = unsafe extern "C" fn(data: *const u8, len: usize) -> i32;
type KeychainFreeCallback = unsafe extern "C" fn(ptr: *mut u8, len: usize);

const IOS_EVENT_CHANGED: u8 = 0;
const IOS_EVENT_REMOTE_PASTE: u8 = 1;
const IOS_EVENT_PAIRING_COMPLETED: u8 = 2;

#[derive(Default)]
struct EventCallbacks {
    on_remote_paste: Option<RemotePasteCb>,
    on_state_change: Option<StateChangeCb>,
    on_ios_event: Option<IosEventCallback>,
}

struct MobileRuntime {
    rt: Runtime,
    engine: Arc<UniSyncEngine>,
    callbacks: Arc<Mutex<EventCallbacks>>,
    callback_worker: CallbackWorker,
    data_dir: PathBuf,
    ios_clipboard_imports: Option<PathBuf>,
    #[cfg(any(target_os = "android", test))]
    clipboard_imports: Option<PathBuf>,
}

static RUNTIME_SLOT: OnceLock<Mutex<Option<MobileRuntime>>> = OnceLock::new();
static PAIRING_ENGINE: Mutex<Option<Weak<UniSyncEngine>>> = Mutex::new(None);
static REGISTERED_SECRET_VAULT: Mutex<Option<Arc<dyn SecretVault>>> = Mutex::new(None);

fn slot() -> &'static Mutex<Option<MobileRuntime>> {
    RUNTIME_SLOT.get_or_init(|| Mutex::new(None))
}

fn lock_slot() -> MutexGuard<'static, Option<MobileRuntime>> {
    slot().lock().unwrap_or_else(|e| e.into_inner())
}

fn lock_pairing() -> MutexGuard<'static, Option<Weak<UniSyncEngine>>> {
    PAIRING_ENGINE.lock().unwrap_or_else(|e| e.into_inner())
}

fn ffi_guard(f: impl FnOnce() -> String) -> String {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|_| err_str("internal native error"))
}

fn ffi_void_guard(f: impl FnOnce()) {
    let _ = catch_unwind(AssertUnwindSafe(f));
}

/// Optional platform hook allowing Android Keystore / iOS Keychain bridges to register
/// a `SecretVault` implementation before starting the engine.
pub fn register_secret_vault(vault: Option<Arc<dyn SecretVault>>) {
    *REGISTERED_SECRET_VAULT
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = vault;
}

/// Hardware-backed symmetric key wrapper (e.g. AndroidKeyStore AES-256-GCM) used by
/// [`WrappedFileSecretVault`] to seal `StoredSecrets` at rest.
pub trait VaultCipher: Send + Sync {
    fn protect(&self, plaintext: &[u8]) -> Result<Vec<u8>, CryptoError>;
    fn unprotect(&self, ciphertext: &[u8]) -> Result<Vec<u8>, CryptoError>;
}

/// Overwrites an on-disk secret file with zeros, syncs, and unlinks it.
fn secure_erase_file(path: &Path) {
    use std::io::Write;
    if !path.is_file() {
        return;
    }
    if let Ok(meta) = std::fs::metadata(path) {
        let len = meta.len() as usize;
        if len > 0 {
            if let Ok(mut file) = std::fs::OpenOptions::new().write(true).open(path) {
                let zeros = vec![0u8; len.min(64 * 1024)];
                let mut remaining = len;
                while remaining > 0 {
                    let chunk = remaining.min(zeros.len());
                    if file.write_all(&zeros[..chunk]).is_err() {
                        break;
                    }
                    remaining -= chunk;
                }
                let _ = file.sync_all();
            }
        }
    }
    let _ = std::fs::remove_file(path);
}

fn same_secrets(a: &StoredSecrets, b: &StoredSecrets) -> bool {
    a.ed25519_secret == b.ed25519_secret
        && a.x25519_secret == b.x25519_secret
        && a.db_master_key == b.db_master_key
        && a.blob_master_key == b.blob_master_key
}

/// Erases a leftover identity file only when it holds exactly the identity already in the
/// platform vault. A different or unreadable file is kept: it may be the only key to the data.
fn erase_matching_legacy_file(legacy_path: &Path, stored: &StoredSecrets) {
    match PlatformSecretVault::new(legacy_path).load_secrets() {
        Ok(Some(legacy)) if same_secrets(&legacy, stored) => secure_erase_file(legacy_path),
        _ => tracing::warn!("identity.vault does not match the platform vault; keeping both"),
    }
}

/// True when there is no database yet, or `db_master_key` opens it.
fn key_opens_database(data_dir: &Path, db_master_key: &[u8; 32]) -> bool {
    let database = data_dir.join("unisync.db");
    !database.is_file() || unisync_core::Storage::open(&database, db_master_key).is_ok()
}

/// A mobile profile whose identity lives in the platform vault must not start without it:
/// generating a replacement identity would leave the existing database unreadable.
fn platform_vault_required(data_dir: &Path) -> bool {
    data_dir.join("identity.vault.sealed").is_file()
        || (data_dir.join("unisync.db").is_file() && !data_dir.join("identity.vault").is_file())
}

/// Chooses the identity an existing profile opens with: `true` for the platform vault,
/// `false` for `identity.vault`. A legacy identity moves into the vault only after it has
/// opened the database, nothing is erased unless the vault holds the same identity, and a
/// profile with no usable identity is an error rather than a reason to create a new one.
fn select_identity(data_dir: &Path, vault: &dyn SecretVault) -> Result<bool, String> {
    const MISMATCH: &str = "The saved identity does not open this clipboard history, so UniSync \
                            did not start. Nothing was changed.";
    let retry = |e: CryptoError| {
        format!("Secure key storage could not be read ({e}). Unlock the device and try again.")
    };
    let legacy_path = data_dir.join("identity.vault");
    let stored = vault.load_secrets().map_err(retry)?;
    let legacy = if legacy_path.is_file() {
        PlatformSecretVault::new(&legacy_path).load_secrets()
    } else {
        Ok(None)
    };
    if let Some(stored) = stored {
        if !legacy_path.is_file() {
            return Ok(true);
        }
        if key_opens_database(data_dir, &stored.db_master_key) {
            erase_matching_legacy_file(&legacy_path, &stored);
            return Ok(true);
        }
        return match legacy {
            Ok(Some(legacy)) if key_opens_database(data_dir, &legacy.db_master_key) => {
                tracing::warn!("using identity.vault: the platform vault holds another identity");
                Ok(false)
            }
            _ => Err(MISMATCH.into()),
        };
    }
    match legacy.map_err(retry)? {
        Some(legacy) => {
            if !key_opens_database(data_dir, &legacy.db_master_key) {
                return Err(MISMATCH.into());
            }
            vault.save_secrets(&legacy).map_err(retry)?;
            match vault.load_secrets().map_err(retry)? {
                Some(saved) if same_secrets(&saved, &legacy) => {}
                _ => return Err(retry(CryptoError::Vault("the identity was not saved".into()))),
            }
            secure_erase_file(&legacy_path);
            Ok(true)
        }
        None if data_dir.join("unisync.db").is_file() => Err(MISMATCH.into()),
        None => Ok(true),
    }
}

/// File-backed [`SecretVault`] whose payload is authenticated and encrypted by a platform
/// hardware cipher (`AndroidKeystoreVault.protect`/`unprotect`), with automatic one-time
/// migration from legacy plaintext `identity.vault`.
pub struct WrappedFileSecretVault {
    sealed_path: PathBuf,
    legacy_path: PathBuf,
    cipher: Arc<dyn VaultCipher>,
}

impl WrappedFileSecretVault {
    pub fn new(sealed_path: PathBuf, legacy_path: PathBuf, cipher: Arc<dyn VaultCipher>) -> Self {
        Self {
            sealed_path,
            legacy_path,
            cipher,
        }
    }

    fn read_sealed(&self) -> Result<StoredSecrets, CryptoError> {
        let raw =
            std::fs::read(&self.sealed_path).map_err(|e| CryptoError::Vault(e.to_string()))?;
        if raw.len() <= WRAPPED_VAULT_MAGIC.len()
            || &raw[..WRAPPED_VAULT_MAGIC.len()] != WRAPPED_VAULT_MAGIC
        {
            return Err(CryptoError::Vault(
                "sealed identity vault has an invalid header".into(),
            ));
        }
        let plain = Zeroizing::new(self.cipher.unprotect(&raw[WRAPPED_VAULT_MAGIC.len()..])?);
        ciborium::from_reader(plain.as_slice())
            .map_err(|e| CryptoError::Serialization(e.to_string()))
    }
}

impl SecretVault for WrappedFileSecretVault {
    fn load_secrets(&self) -> Result<Option<StoredSecrets>, CryptoError> {
        let data_dir = self.legacy_path.parent().unwrap_or_else(|| Path::new("."));
        if self.sealed_path.is_file() {
            let secrets = self.read_sealed()?;
            if self.legacy_path.is_file() && key_opens_database(data_dir, &secrets.db_master_key) {
                erase_matching_legacy_file(&self.legacy_path, &secrets);
            }
            return Ok(Some(secrets));
        }
        if self.legacy_path.is_file() {
            let legacy = PlatformSecretVault::new(&self.legacy_path);
            if let Some(secrets) = legacy
                .load_secrets()?
                .filter(|secrets| key_opens_database(data_dir, &secrets.db_master_key))
            {
                self.save_secrets(&secrets)?;
                // Confirm the hardware-sealed file decrypts cleanly before erasing legacy plaintext.
                let verified = self.read_sealed()?;
                if !same_secrets(&verified, &secrets) {
                    return Err(CryptoError::Vault(
                        "the sealed identity differs from identity.vault; both are kept".into(),
                    ));
                }
                secure_erase_file(&self.legacy_path);
                return Ok(Some(verified));
            }
        }
        Ok(None)
    }

    fn save_secrets(&self, secrets: &StoredSecrets) -> Result<(), CryptoError> {
        use std::io::Write;
        if let Some(parent) = self.sealed_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| CryptoError::Vault(e.to_string()))?;
        }
        let mut plain = Zeroizing::new(Vec::new());
        ciborium::into_writer(secrets, &mut *plain)
            .map_err(|e| CryptoError::Serialization(e.to_string()))?;
        let wrapped = self.cipher.protect(&plain)?;
        drop(plain);

        let mut payload = Vec::with_capacity(WRAPPED_VAULT_MAGIC.len() + wrapped.len());
        payload.extend_from_slice(WRAPPED_VAULT_MAGIC);
        payload.extend_from_slice(&wrapped);

        let base_name = self
            .sealed_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("identity.vault.sealed");
        let tmp = self
            .sealed_path
            .with_file_name(format!(".{base_name}.{}.tmp", Uuid::new_v4()));

        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }

        let write_res = (|| -> std::io::Result<()> {
            let mut file = opts.open(&tmp)?;
            file.write_all(&payload)?;
            file.sync_all()?;
            Ok(())
        })();
        if let Err(e) = write_res {
            let _ = std::fs::remove_file(&tmp);
            return Err(CryptoError::Vault(e.to_string()));
        }
        if let Err(e) = std::fs::rename(&tmp, &self.sealed_path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(CryptoError::Vault(e.to_string()));
        }
        Ok(())
    }
}

/// C-ABI callback-backed [`SecretVault`] bridging iOS `SharedKeychainVault` into `UniSyncEngine`.
struct CKeychainSecretVault {
    load_cb: KeychainLoadCallback,
    save_cb: KeychainSaveCallback,
    free_cb: KeychainFreeCallback,
}

impl SecretVault for CKeychainSecretVault {
    fn load_secrets(&self) -> Result<Option<StoredSecrets>, CryptoError> {
        let mut out_ptr: *mut u8 = std::ptr::null_mut();
        let mut out_len: usize = 0;
        let status = unsafe { (self.load_cb)(&mut out_ptr, &mut out_len) };
        if status == 1 {
            if !out_ptr.is_null() {
                unsafe { (self.free_cb)(out_ptr, out_len) };
            }
            return Ok(None);
        }
        if status != 0 {
            if !out_ptr.is_null() {
                unsafe { (self.free_cb)(out_ptr, out_len) };
            }
            return Err(CryptoError::Vault(format!(
                "keychain load callback failed (status {status})"
            )));
        }
        if out_ptr.is_null() || out_len == 0 || out_len > MAX_VAULT_BYTES {
            if !out_ptr.is_null() {
                unsafe { (self.free_cb)(out_ptr, out_len) };
            }
            return Err(CryptoError::Vault(
                "keychain load callback returned an invalid buffer".into(),
            ));
        }
        let raw = unsafe {
            let slice = std::slice::from_raw_parts_mut(out_ptr, out_len);
            let copied = Zeroizing::new(slice.to_vec());
            slice.zeroize();
            (self.free_cb)(out_ptr, out_len);
            copied
        };
        let secrets: StoredSecrets = ciborium::from_reader(raw.as_slice())
            .map_err(|e| CryptoError::Serialization(e.to_string()))?;
        Ok(Some(secrets))
    }

    fn save_secrets(&self, secrets: &StoredSecrets) -> Result<(), CryptoError> {
        let mut plain = Zeroizing::new(Vec::new());
        ciborium::into_writer(secrets, &mut *plain)
            .map_err(|e| CryptoError::Serialization(e.to_string()))?;
        let status = unsafe { (self.save_cb)(plain.as_ptr(), plain.len()) };
        if status != 0 {
            return Err(CryptoError::Vault(format!(
                "keychain save callback failed (status {status})"
            )));
        }
        Ok(())
    }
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

fn engine_info_json(engine: &UniSyncEngine, already_running: bool) -> serde_json::Value {
    let mut info = serde_json::json!({
        "device_id": engine.device_id().to_hex(),
        "quic_addr": engine.local_quic_addr().to_string(),
        "iroh_node_id": engine.iroh_node_id(),
        "app_version": env!("CARGO_PKG_VERSION"),
    });
    if already_running {
        info["already_running"] = serde_json::json!(true);
    }
    info
}

fn text_spilled(rec: &PasteRecord) -> bool {
    rec.representations.iter().any(|rep| {
        rep.blob_ref.is_some() && matches!(rep.rep_type, PasteType::Text | PasteType::Color | PasteType::Url | PasteType::Html | PasteType::Rtf)
    })
}

fn record_to_json(engine: &UniSyncEngine, rec: &PasteRecord) -> serde_json::Value {
    let (confirmed, gated) = engine
        .clipboard_delivery_receipts(rec.id)
        .unwrap_or_default();
    let origin_name = engine
        .active_members()
        .into_iter()
        .find(|m| m.device_id == rec.origin_device_id)
        .map(|m| m.device_name)
        .unwrap_or_else(|| {
            let hex = rec.origin_device_id.to_hex();
            hex.chars().take(8).collect()
        });

    let blob_ref = rec.representations.iter().find_map(|r| r.blob_ref.as_ref());

    let mut json = serde_json::json!({
        "id": rec.id.to_string(),
        "origin_device_id": rec.origin_device_id.to_hex(),
        "origin_device_name": origin_name,
        "created_ms": rec.created_hlc.physical_ms,
        "updated_ms": rec.updated_hlc.physical_ms,
        "copied_ms": rec.last_copied_hlc().physical_ms,
        "copied_logical": rec.last_copied_hlc().logical,
        "copied_device_id": rec.last_copied_hlc().node_id.to_hex(),
        "updated_device_id": rec.updated_hlc.node_id.to_hex(),
        "primary_type": format!("{:?}", rec.primary_type),
        "preview_text": rec.plain_text_preview().unwrap_or_default(),
        "source_app_name": rec.source_app_name,
        "is_code_snippet": rec.is_code_snippet,
        "code_language": rec.code_language,
        "is_pinned": rec.is_pinned,
        "kept_offline": engine.clipboard_item_kept_offline(rec.id),
        "gated_peer_ids": gated.into_iter().map(|id| id.to_hex()).collect::<Vec<_>>(),
        "acked_peer_ids": confirmed.into_iter().map(|id| id.to_hex()).collect::<Vec<_>>(),
        "tags": rec.tags,
        "ocr_text": rec.ocr_text,
        "url_title": rec.url_title,
        "total_size_bytes": rec.total_size_bytes,
        "file_name": blob_ref.and_then(|b| b.file_name.clone()),
        "source_app_id": rec.source_app_id,
        "color_info": rec.color_info,
        "space_id": engine.get_item_space_info(rec.id).ok().map(|i| i.space_id.as_str()),
        "file_entries": blob_ref.map(|b| b.file_manifest.iter().map(|e| serde_json::json!({
            "relative_path": e.relative_path,
            "size_bytes": e.size_bytes,
            "is_dir": e.is_dir,
        })).collect::<Vec<_>>()).unwrap_or_default(),
        "image_width": blob_ref.and_then(|b| b.image_width),
        "image_height": blob_ref.and_then(|b| b.image_height),
        "thumbnail_b64": blob_ref.and_then(|b| b.thumbnail_bytes.as_ref().map(|bytes| B64.encode(bytes))),
        "blob_cached": blob_ref.map(|b| engine.bundle_available(b)).unwrap_or(true),
        "expires_at_ms": rec.expires_at_ms,
        "otp_info": rec.otp_info,
        "smart_lens": classify_smart_lens(rec),
        "detected_entities": detect_entities(rec),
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
        json["updated_logical"] = rec.updated_hlc.logical.into();
        json["text_spilled"] = text_spilled(rec).into();
        json["manifest_spilled"] = rec.representations.iter().any(|r| r.mime_type == unisync_core::SPILLED_MANIFEST_MIME).into();
        if let Some(html) = rec
            .representations
            .iter()
            .find(|r| r.rep_type == PasteType::Html && r.blob_ref.is_none())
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

enum CallbackDispatch {
    RemotePaste(Uuid, unisync_protocol::HlcTimestamp, [u8; 32]),
    Changed(u8),
}

struct CallbackWorker {
    stopping: Arc<AtomicBool>,
    forwarder: tokio::task::AbortHandle,
    thread: std::thread::JoinHandle<()>,
    #[cfg(test)]
    queue: tokio::sync::mpsc::WeakSender<CallbackDispatch>,
}

impl CallbackWorker {
    fn stop(self) {
        self.stopping.store(true, Ordering::Release);
        self.forwarder.abort();
        // A callback may call stop itself. It can finish its current invocation, but the
        // stop flag prevents it from calling any more foreign callbacks from this run.
        if self.thread.thread().id() != std::thread::current().id() {
            let _ = self.thread.join();
        }
    }
}

fn forward_events(
    rt: &Runtime,
    engine: &Arc<UniSyncEngine>,
    callbacks: Arc<Mutex<EventCallbacks>>,
) -> std::io::Result<CallbackWorker> {
    let mut rx = engine.subscribe_reliable();
    let stopping = Arc::new(AtomicBool::new(false));

    // Dedicated OS callback thread keeps blocking foreign callbacks (Android JNI / iOS C)
    // completely off the Tokio async worker pool and preserves event ordering.
    let (cb_tx, cb_rx) = tokio::sync::mpsc::channel::<CallbackDispatch>(256);
    #[cfg(test)]
    let queue = cb_tx.downgrade();
    let thread = spawn_callback_thread(Arc::downgrade(engine), callbacks, stopping.clone(), cb_rx)?;

    let forwarder = rt.spawn(async move {
        while let Some(event) = rx.recv().await {
            let dispatch = match event {
                ReliableEngineEvent::Event(event) => match *event {
                    EngineEvent::RemotePasteReceived(rec) => CallbackDispatch::RemotePaste(rec.id, rec.updated_hlc, rec.content_hash),
                    EngineEvent::PairingCompleted { .. } => {
                        CallbackDispatch::Changed(IOS_EVENT_PAIRING_COMPLETED)
                    }
                    _ => CallbackDispatch::Changed(IOS_EVENT_CHANGED),
                },
                ReliableEngineEvent::UrgentLagged { .. }
                | ReliableEngineEvent::NonUrgentLagged { .. } => {
                    CallbackDispatch::Changed(IOS_EVENT_CHANGED)
                }
            };
            // Yield while the foreign callback thread catches up. A lag notification requests a
            // refresh without treating clipboard history as a fresh arrival.
            if cb_tx.send(dispatch).await.is_err() {
                break;
            }
        }
    });
    Ok(CallbackWorker {
        stopping,
        forwarder: forwarder.abort_handle(),
        thread,
        #[cfg(test)]
        queue,
    })
}

fn spawn_callback_thread(
    callback_engine: Weak<UniSyncEngine>,
    callbacks: Arc<Mutex<EventCallbacks>>,
    stopping: Arc<AtomicBool>,
    mut cb_rx: tokio::sync::mpsc::Receiver<CallbackDispatch>,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("unisync-ffi-cb".into())
        .spawn(move || {
            while let Some(msg) = cb_rx.blocking_recv() {
                if stopping.load(Ordering::Acquire) {
                    break;
                }
                let (on_remote, on_change, on_ios) = {
                    let guard = callbacks.lock().unwrap_or_else(|e| e.into_inner());
                    (
                        guard.on_remote_paste.clone(),
                        guard.on_state_change.clone(),
                        guard.on_ios_event,
                    )
                };
                let (kind, item_id, json) = match msg {
                    CallbackDispatch::RemotePaste(id, copied, content_hash) => match catch_unwind(AssertUnwindSafe(|| {
                        let engine = callback_engine.upgrade()?;
                        // A queued clip can be hidden or edited before we deliver it.
                        workspace::require_visible(&engine, id).ok()?;
                        let mut record = engine.storage().visible_item(id).ok()??.0;
                        if record.content_hash != content_hash || record.last_copied_hlc() > copied {
                            return Some((IOS_EVENT_CHANGED, None, None));
                        }
                        // Loading the latest metadata must not turn an old copy into a new one.
                        record.updated_hlc = copied;
                        let json = if on_remote.is_some() {
                            Some(record_to_json(&engine, &record).to_string())
                        } else {
                            None
                        };
                        Some((IOS_EVENT_REMOTE_PASTE, Some(id), json))
                    })) {
                        Ok(Some(event)) => event,
                        Ok(None) => continue,
                        Err(_) => {
                            tracing::warn!("mobile clipboard event resolution panicked");
                            continue;
                        }
                    },
                    CallbackDispatch::Changed(kind) => (kind, None, None),
                };
                if stopping.load(Ordering::Acquire) {
                    break;
                }
                if let Some(cb) = on_ios {
                    let _ = catch_unwind(AssertUnwindSafe(|| {
                        let item_id = item_id.and_then(|id| CString::new(id.to_string()).ok());
                        let ptr = item_id.as_ref().map_or(std::ptr::null(), |id| id.as_ptr());
                        cb(kind, ptr);
                    }));
                }
                if stopping.load(Ordering::Acquire) {
                    break;
                }
                if let (Some(cb), Some(json)) = (on_remote, json) {
                    let _ = catch_unwind(AssertUnwindSafe(|| cb(json)));
                }
                if stopping.load(Ordering::Acquire) {
                    break;
                }
                if let Some(cb) = on_change {
                    let _ = catch_unwind(AssertUnwindSafe(|| cb()));
                }
            }
        })
}

/// Worker stack size for `low_memory` (iOS Share Extension) Tokio runtimes.
/// Stack pages are lazily committed by the OS, so 1 MiB release / 2 MiB debug keeps
/// physical RSS low while preventing stack overflows in deep `iroh`/`rustls`/`quinn` frames.
#[cfg(debug_assertions)]
const LOW_MEMORY_WORKER_STACK_BYTES: usize = 2 * 1024 * 1024;
#[cfg(not(debug_assertions))]
const LOW_MEMORY_WORKER_STACK_BYTES: usize = 1024 * 1024;

fn build_runtime(low_memory: bool) -> std::io::Result<Runtime> {
    if low_memory {
        Builder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(4)
            .thread_stack_size(LOW_MEMORY_WORKER_STACK_BYTES)
            .thread_name("unisync-ext")
            .enable_all()
            .build()
    } else {
        Runtime::new()
    }
}

fn parse_env_flag(raw: Option<&str>) -> bool {
    raw.map(str::trim).is_some_and(|v| {
        v == "1" || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("yes")
    })
}

#[cfg(not(test))]
fn env_flag_enabled(name: &str) -> bool {
    parse_env_flag(std::env::var(name).ok().as_deref())
}

/// Applies explicit opt-in network-isolation flags (used by automated iOS/Android UI tests so
/// headless test runs bind ephemeral loopback ports without broadcasting fake test simulators
/// over real LAN mDNS or opening public iroh relay connections). Production and interactive
/// developer Simulator QA launches leave all flags unset and keep full LAN + iroh discovery.
fn configure_mobile_network(
    cfg: &mut EngineConfig,
    port: u16,
    loopback_only: bool,
    disable_mdns: bool,
    disable_iroh: bool,
) {
    if loopback_only {
        cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;
    } else {
        cfg.bind_addr = SocketAddr::new(
            IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            if port == 0 { DEFAULT_QUIC_PORT } else { port },
        );
        if disable_mdns {
            cfg.enable_mdns = false;
        }
        if disable_iroh {
            cfg.enable_iroh = false;
        }
    }
}

/// Core shared command dispatcher used by BOTH Android JNI and iOS C-ABI.
pub mod core_bridge {
    use super::*;

    fn with_engine<T>(f: impl FnOnce(&Arc<UniSyncEngine>) -> T) -> Result<T, &'static str> {
        let engine = {
            let guard = lock_slot();
            let Some(mr) = guard.as_ref() else {
                return Err("engine not started");
            };
            mr.engine.clone()
        };
        Ok(f(&engine))
    }

    /// Runs an async future on the active Tokio runtime while dropping `RUNTIME_SLOT`
    /// BEFORE awaiting completion, so unrelated bridge calls never stall or deadlock.
    fn on_runtime<F, T>(make: impl FnOnce(Arc<UniSyncEngine>) -> F) -> Result<T, &'static str>
    where
        F: std::future::Future<Output = T> + Send + 'static,
        T: Send + 'static,
    {
        let receive = {
            let guard = lock_slot();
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

    fn run_async_or_standalone<F, T>(fut: F) -> Result<T, String>
    where
        F: std::future::Future<Output = T> + Send + 'static,
        T: Send + 'static,
    {
        let handle = {
            let guard = lock_slot();
            guard.as_ref().map(|mr| mr.rt.handle().clone())
        };
        if let Some(handle) = handle {
            let (send, receive) = std::sync::mpsc::sync_channel(1);
            handle.spawn(async move {
                let _ = send.send(fut.await);
            });
            receive
                .recv()
                .map_err(|_| "The native operation was interrupted.".to_string())
        } else {
            let rt = Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| e.to_string())?;
            Ok(rt.block_on(fut))
        }
    }

    pub fn start_engine(
        data_dir: String,
        device_name: String,
        platform: PlatformKind,
        port: u16,
        on_remote_paste: Option<RemotePasteCb>,
        on_state_change: Option<StateChangeCb>,
    ) -> String {
        start_engine_with_options(
            data_dir,
            device_name,
            platform,
            port,
            on_remote_paste,
            on_state_change,
            None,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn start_engine_with_options(
        data_dir: String,
        device_name: String,
        platform: PlatformKind,
        port: u16,
        on_remote_paste: Option<RemotePasteCb>,
        on_state_change: Option<StateChangeCb>,
        on_ios_event: Option<IosEventCallback>,
        low_memory: bool,
    ) -> String {
        if data_dir.trim().is_empty() {
            return err_str("data_dir must not be empty");
        }
        let mut guard = lock_slot();
        if let Some(mr) = guard.as_ref() {
            let requested = Path::new(&data_dir);
            let same_profile = match (
                std::fs::canonicalize(requested),
                std::fs::canonicalize(&mr.data_dir),
            ) {
                (Ok(a), Ok(b)) => a == b,
                _ => requested == mr.data_dir,
            };
            if !same_profile {
                return err_str(
                    "UniSync is already running with a different data directory. Stop it first.",
                );
            }
            let mut cbs = mr.callbacks.lock().unwrap_or_else(|e| e.into_inner());
            if on_remote_paste.is_some() {
                cbs.on_remote_paste = on_remote_paste;
            }
            if on_state_change.is_some() {
                cbs.on_state_change = on_state_change;
            }
            if on_ios_event.is_some() {
                cbs.on_ios_event = on_ios_event;
            }
            drop(cbs);
            if !device_name.trim().is_empty() {
                let _ = mr.engine.try_update_device_name(device_name);
            }
            return ok_str(engine_info_json(&mr.engine, true));
        }

        let rt = match build_runtime(low_memory) {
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
        workspace::controls::apply_persisted_config(&mut cfg);
        cfg.enable_clipboard_download_worker = !low_memory;
        #[cfg(not(test))]
        {
            configure_mobile_network(
                &mut cfg,
                port,
                env_flag_enabled("UNISYNC_LOOPBACK_ONLY"),
                env_flag_enabled("UNISYNC_DISABLE_MDNS"),
                env_flag_enabled("UNISYNC_DISABLE_IROH"),
            );
        }
        #[cfg(test)]
        {
            // Keep FFI unit tests isolated from host UDP 14129, LAN mDNS, and public iroh DERP
            // relays so parallel test runs never contend on ports or stall teardown.
            cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
            cfg.enable_mdns = false;
            cfg.enable_iroh = false;
            cfg.url_previews_enabled = false;
        }
        let mut registered_vault = REGISTERED_SECRET_VAULT
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if registered_vault.is_none()
            && matches!(platform, PlatformKind::Android | PlatformKind::Ios)
            && platform_vault_required(&cfg.data_dir)
        {
            rt.shutdown_timeout(std::time::Duration::from_secs(1));
            return err_str(
                "Secure key storage is unavailable, so UniSync did not start. Unlock the device and try again.",
            );
        }
        if let Some(vault) = registered_vault.clone() {
            match select_identity(&cfg.data_dir, vault.as_ref()) {
                Ok(true) => {}
                Ok(false) => registered_vault = None,
                Err(message) => {
                    rt.shutdown_timeout(std::time::Duration::from_secs(1));
                    return err_str(message);
                }
            }
        }
        cfg.secret_vault = registered_vault;

        let profile_dir = cfg.data_dir.clone();
        let engine = match rt.block_on(UniSyncEngine::start(cfg)) {
            Ok(e) => e,
            Err(e) => {
                rt.shutdown_timeout(std::time::Duration::from_secs(1));
                return err_str(format!("engine start failed: {e}"));
            }
        };

        let callbacks = Arc::new(Mutex::new(EventCallbacks {
            on_remote_paste,
            on_state_change,
            on_ios_event,
        }));
        let callback_worker = match forward_events(&rt, &engine, callbacks.clone()) {
            Ok(worker) => worker,
            Err(error) => {
                engine.shutdown();
                drop(engine);
                rt.shutdown_timeout(std::time::Duration::from_secs(1));
                return err_str(format!("mobile callback thread failed to start: {error}"));
            }
        };

        let info = engine_info_json(&engine, false);
        *lock_pairing() = Some(Arc::downgrade(&engine));
        *guard = Some(MobileRuntime {
            rt,
            engine,
            callbacks,
            callback_worker,
            data_dir: profile_dir,
            ios_clipboard_imports,
            #[cfg(any(target_os = "android", test))]
            clipboard_imports,
        });
        ok_str(info)
    }

    pub fn stop_engine() -> String {
        let taken = {
            let mut guard = lock_slot();
            *lock_pairing() = None;
            guard.take()
        };
        if let Some(mr) = taken {
            let MobileRuntime {
                rt,
                engine,
                callback_worker,
                ..
            } = mr;
            callback_worker.stop();
            engine.shutdown();
            drop(engine);
            // Bound runtime teardown so stalled blocking DNS/OS threads never hang stop_engine()
            // indefinitely, and offload if called from inside an async context to avoid Tokio panic.
            let teardown = std::time::Duration::from_secs(2);
            if tokio::runtime::Handle::try_current().is_ok() {
                let _ = std::thread::Builder::new()
                    .name("unisync-rt-drop".into())
                    .spawn(move || rt.shutdown_timeout(teardown));
            } else {
                rt.shutdown_timeout(teardown);
            }
        }
        ok_str(serde_json::json!({ "stopped": true }))
    }

    pub fn get_status() -> String {
        match on_runtime(|engine| async move {
            let self_id = engine.device_id();
            let snap = engine.circle_snapshot();
            let prof = engine.local_profile();
            let presence = ffi_presence(&engine).await;
            let peers =
                serde_json::to_value(&presence.peers).unwrap_or_else(|_| serde_json::json!([]));

            ok_str(serde_json::json!({
                "device_id": self_id.to_hex(),
                "device_name": prof.device_name,
                "platform": prof.platform.display_name(),
                "app_version": env!("CARGO_PKG_VERSION"),
                "circle_id": snap.as_ref().map(|s| s.latest_epoch.body.circle_id.to_hex()),
                "circle_epoch": snap.as_ref().map(|s| s.latest_epoch.body.epoch).unwrap_or(0),
                "quic_addr": engine.local_quic_addr().to_string(),
                "iroh_node_id": engine.iroh_node_id(),
                "peers": peers,
                "nearby_unpaired": presence.nearby_unpaired,
                "nearby_pairing": engine.nearby_pairing_prompt(),
            }))
        }) {
            Ok(resp) => resp,
            Err(e) => err_str(e),
        }
    }

    pub fn get_clipboard_download_policy() -> String {
        let engine = lock_pairing().as_ref().and_then(Weak::upgrade);
        match engine {
            Some(engine) => ok_str(engine.clipboard_download_policy()),
            None => err_str("engine not started"),
        }
    }

    pub fn set_clipboard_download_policy(
        mode: String,
        limit_bytes: u64,
        apply_to_circle: bool,
    ) -> String {
        let mode = match mode.as_str() {
            "off" => ClipboardDownloadMode::Off,
            "text_only" => ClipboardDownloadMode::TextOnly,
            "size_limit" => ClipboardDownloadMode::SizeLimit,
            _ => return err_str("invalid clipboard download mode"),
        };
        let engine = lock_pairing().as_ref().and_then(Weak::upgrade);
        let Some(engine) = engine else {
            return err_str("engine not started");
        };
        match engine.set_clipboard_download_policy(
            ClipboardDownloadPolicy { mode, limit_bytes },
            apply_to_circle,
        ) {
            Ok(state) => ok_str(state),
            Err(error) => err_str(error.to_string()),
        }
    }

    pub fn keep_clipboard_item_offline(id: String) -> String {
        let Ok(id) = Uuid::parse_str(&id) else {
            return err_str("invalid clipboard item ID");
        };
        match on_runtime(move |engine| async move {
            workspace::require_visible(&engine, id)?;
            engine
                .keep_clipboard_item_offline(id)
                .await
                .map_err(|e| e.to_string())
        }) {
            Ok(Ok(())) => ok_str(serde_json::json!({ "kept_offline": true })),
            Ok(Err(error)) => err_str(error.to_string()),
            Err(e) => err_str(e),
        }
    }

    pub fn clipboard_delivery_status(id: String) -> String {
        let Ok(id) = Uuid::parse_str(&id) else {
            return err_str("invalid clipboard item ID");
        };
        let engine = lock_pairing().as_ref().and_then(Weak::upgrade);
        let Some(engine) = engine else {
            return err_str("engine not started");
        };
        if let Err(reason) = workspace::require_visible(&engine, id) {
            return err_str(reason);
        }
        let (eligible, gated) = match engine.clipboard_delivery_audience(id) {
            Ok(audience) => audience,
            Err(error) => return err_str(error.to_string()),
        };
        match engine.clipboard_delivery_acks(id) {
            Ok(peers) => ok_str(serde_json::json!({
                "eligible_peer_ids": eligible.iter().map(|peer| peer.to_hex()).collect::<Vec<_>>(),
                "gated_peer_ids": gated.iter().map(|peer| peer.to_hex()).collect::<Vec<_>>(),
                "acknowledged_device_ids": peers.iter().filter(|peer| eligible.contains(peer)).map(|peer| peer.to_hex()).collect::<Vec<_>>()
            })),
            Err(error) => err_str(error.to_string()),
        }
    }

    pub(super) fn rebase_ios_clipboard_paths(legacy: PathBuf, shared: PathBuf) -> String {
        if !legacy.is_absolute() || !shared.is_absolute() {
            return err_str("invalid clipboard profile path");
        }
        let runtime = lock_slot();
        if runtime.is_some() {
            return err_str("stop UniSync before migrating clipboard paths");
        }
        let database = shared.join("unisync.db");
        if !database.is_file() {
            return ok_str(serde_json::json!({ "rebased": 0 }));
        }
        let identity_path = shared.join("identity.vault");
        let result = (|| -> Result<usize, unisync_core::EngineError> {
            let custom_vault = REGISTERED_SECRET_VAULT
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            let custom_secrets = match custom_vault {
                Some(vault)
                    if select_identity(&shared, vault.as_ref())
                        .map_err(unisync_core::EngineError::State)? =>
                {
                    vault.load_secrets()?
                }
                _ => None,
            };
            let identity = match custom_secrets {
                Some(secrets) => unisync_core::DeviceIdentity::from_secrets(secrets),
                None => {
                    if !identity_path.is_file() {
                        return Err(unisync_core::EngineError::State(
                            "migrated clipboard identity is missing".into(),
                        ));
                    }
                    unisync_core::PlatformSecretVault::new(identity_path)
                        .load_or_create_identity()?
                }
            };
            let storage = unisync_core::Storage::open(database, identity.db_master_key())?;
            Ok(storage.rebase_clipboard_profile_paths(&legacy, &shared)?)
        })();
        match result {
            Ok(count) => ok_str(serde_json::json!({ "rebased": count })),
            Err(error) => err_str(error.to_string()),
        }
    }

    /// Wakes the engine supervisor after the app returns to the foreground.
    pub fn refresh_connectivity() -> String {
        match with_engine(|engine| {
            engine.refresh_connectivity();
            ok_str(serde_json::json!({ "refreshed": true }))
        }) {
            Ok(resp) => resp,
            Err(e) => err_str(e),
        }
    }

    pub fn workspace_request(operation: String, arguments: String) -> String {
        let arguments = Zeroizing::new(arguments);
        let Ok(args @ serde_json::Value::Object(_)) = serde_json::from_str(&arguments) else {
            return err_str("Expected a workspace argument object");
        };
        match on_runtime(move |engine| workspace::request(engine, operation, args)) {
            Ok(Ok(result)) => ok_str(result),
            Ok(Err(error)) => err_str(error),
            Err(error) => err_str(error),
        }
    }

    pub fn search_items(query: Option<String>, pinned_only: bool, limit: u32) -> String {
        let query = query.filter(|q| !q.is_empty());
        match with_engine(|engine| {
            match engine.search_extended(&ShelfSearchFilter {
                query,
                pinned_only,
                limit,
                space_id: workspace::scope(engine),
                ..Default::default()
            }) {
                Ok(mut items) => {
                    let spaces = engine.get_spaces_state();
                    if spaces.enabled && spaces.work_safe {
                        let ids: Vec<_> = items.iter().map(|item| item.id).collect();
                        let Ok(info) = engine.get_items_space_info(&ids) else {
                            return err_str("Could not verify Work Safe visibility");
                        };
                        items.retain(|item| {
                            info.get(&item.id)
                                .is_some_and(|i| i.space_id == unisync_protocol::SpaceId::Work)
                        });
                    }
                    let list: Vec<serde_json::Value> =
                        items.iter().map(|r| record_to_json(engine, r)).collect();
                    ok_str(list)
                }
                Err(e) => err_str(e.to_string()),
            }
        }) {
            Ok(resp) => resp,
            Err(e) => err_str(e),
        }
    }

    pub fn capture_text(
        text: String,
        html: Option<String>,
        source_app: Option<String>,
        is_sensitive: bool,
    ) -> String {
        capture_text_representations(text, html, None, source_app, is_sensitive, Vec::new(), false)
    }

    fn capture_result(engine: &Arc<UniSyncEngine>, rec: &PasteRecord) -> serde_json::Value {
        let mut result = record_to_json(engine, rec);
        if matches!(engine.local_profile().platform, PlatformKind::Ios | PlatformKind::Android) {
            result["capture_ticket"] = serde_json::json!(workspace::share::issue(engine, rec));
        }
        result
    }

    pub(super) fn capture_text_representations(
        text: String,
        html: Option<String>,
        rtf: Option<Vec<u8>>,
        source_app: Option<String>,
        is_sensitive: bool,
        advertised_formats: Vec<String>,
        team_only: bool,
    ) -> String {
        match on_runtime(move |engine| async move {
            let probe = ClipboardProbe {
                platform: Some(engine.local_profile().platform),
                android_is_sensitive: is_sensitive,
                source_app_name: source_app,
                advertised_formats,
                team_only,
                ..Default::default()
            };
            let result = if team_only {
                engine.capture_manual_text(text, html, rtf, &probe).await
            } else {
                engine.capture_local_text(text, html, rtf, &probe).await
            };
            match result {
                Ok(Some(rec)) => ok_str(capture_result(&engine, &rec)),
                Ok(None) => ok_str(serde_json::json!({ "suppressed": true })),
                Err(e) => err_str(e.to_string()),
            }
        }) {
            Ok(resp) => resp,
            Err(e) => err_str(e),
        }
    }

    pub fn capture_image(bytes: Vec<u8>, mime_type: String, source_app: Option<String>) -> String {
        capture_image_representations(bytes, mime_type, source_app, None, Vec::new(), false)
    }

    #[cfg(any(target_os = "android", test))]
    pub(super) fn capture_screenshot(
        bytes: Vec<u8>, mime: String, share: bool, previous: Option<Uuid>,
        history_at_ms: impl FnOnce() -> i64 + Send + 'static,
    ) -> String {
        if bytes.is_empty() || bytes.len() > MAX_ANDROID_IMAGE_BYTES {
            return err_str("Invalid screenshot size");
        }
        save_screenshot(bytes, mime, share, None, previous, history_at_ms)
    }

    /// Import a large, already verified MediaStore revision without a full JVM byte array.
    /// Use the screenshot policy, including local-only capture, even on the file path.
    #[cfg(any(target_os = "android", test))]
    pub(super) fn capture_screenshot_file(
        path: String,
        mime: String,
        share: bool,
        preview: Option<Vec<u8>>,
        previous: Option<Uuid>,
        history_at_ms: impl FnOnce() -> i64 + Send + 'static,
    ) -> String {
        use std::io::Read;
        let Ok(file) = std::fs::File::open(path) else {
            return err_str("Cannot open screenshot");
        };
        let len = match file.metadata() {
            Ok(meta) if meta.is_file() && (1..=MAX_FFI_IMAGE_BYTES as u64).contains(&meta.len()) => meta.len(),
            _ => return err_str("Invalid screenshot size"),
        };
        let mut bytes = Vec::new();
        if bytes.try_reserve_exact(len as usize + 1).is_err()
            || file.take(len + 1).read_to_end(&mut bytes).is_err()
            || bytes.len() as u64 != len
        {
            return err_str("Could not read complete screenshot");
        }
        save_screenshot(bytes, mime, share, preview, previous, history_at_ms)
    }

    #[cfg(any(target_os = "android", test))]
    fn save_screenshot(
        bytes: Vec<u8>, mime: String, share: bool, preview: Option<Vec<u8>>,
        previous: Option<Uuid>,
        history_at_ms: impl FnOnce() -> i64 + Send + 'static,
    ) -> String {
        let history_at_ms = move || match history_at_ms() {
            ..0 => Err(unisync_core::EngineError::State("Screenshot capture was interrupted".into())),
            0 => Ok(None),
            ms => Ok(Some(ms as u64)),
        };
        on_runtime(move |engine| async move {
            match engine.capture_screenshot_revision(bytes, mime, share, preview, previous, history_at_ms).await {
                Ok(Some(rec)) => ok_str(record_to_json(&engine, &rec)),
                Ok(None) => ok_str(serde_json::json!({ "suppressed": true })),
                Err(e) => err_str(e.to_string()),
            }
        }).unwrap_or_else(err_str)
    }

    pub fn capture_image_file(
        path: String,
        mime_type: String,
        source_app: Option<String>,
        team_only: bool,
    ) -> String {
        if path.trim().is_empty() {
            return err_str("image path must not be empty");
        }
        let pb = PathBuf::from(path);
        let meta = match std::fs::metadata(&pb) {
            Ok(m) if m.is_file() => m,
            Ok(_) => return err_str("image path is not a file"),
            Err(e) => return err_str(format!("cannot read image file: {e}")),
        };
        if meta.len() == 0 || meta.len() > MAX_FFI_IMAGE_BYTES as u64 {
            return err_str("image file exceeds allowed size bounds");
        }
        let bytes = match std::fs::read(&pb) {
            Ok(b) => b,
            Err(e) => return err_str(format!("cannot read image file: {e}")),
        };
        capture_image_representations(bytes, mime_type, source_app, None, Vec::new(), team_only)
    }

    pub(super) fn capture_image_representations(
        bytes: Vec<u8>,
        mime_type: String,
        source_app: Option<String>,
        thumbnail: Option<Vec<u8>>,
        advertised_formats: Vec<String>,
        team_only: bool,
    ) -> String {
        if bytes.is_empty() || bytes.len() > MAX_FFI_IMAGE_BYTES {
            return err_str("Invalid image bytes.");
        }
        match on_runtime(move |engine| async move {
            let probe = ClipboardProbe {
                platform: Some(engine.local_profile().platform),
                source_app_name: source_app,
                advertised_formats,
                team_only,
                ..Default::default()
            };
            let result = if team_only {
                engine.capture_manual_image(bytes, mime_type, None, None, thumbnail, &probe).await
            } else {
                engine.capture_local_image(bytes, mime_type, None, None, thumbnail, &probe).await
            };
            match result {
                Ok(Some(rec)) => ok_str(capture_result(&engine, &rec)),
                Ok(None) => ok_str(serde_json::json!({ "suppressed": true })),
                Err(e) => err_str(e.to_string()),
            }
        }) {
            Ok(resp) => resp,
            Err(e) => err_str(e),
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
        capture_files_with_formats(paths, source_app, report_retained, Vec::new(), false)
    }

    pub(super) fn capture_files_with_formats(
        paths: Vec<PathBuf>,
        source_app: Option<String>,
        report_retained: bool,
        advertised_formats: Vec<String>,
        team_only: bool,
    ) -> String {
        match on_runtime(move |engine| async move {
            let probe = ClipboardProbe {
                platform: Some(engine.local_profile().platform),
                source_app_name: source_app,
                advertised_formats,
                team_only,
                ..Default::default()
            };
            let mut retained = Vec::new();
            if report_retained {
                let threshold = engine.blob_store().ref_threshold();
                retained.extend(
                    paths
                        .iter()
                        .filter(|path| path.metadata().is_ok_and(|meta| meta.len() > threshold))
                        .cloned(),
                );
            }
            let result = if team_only {
                engine.capture_manual_files(paths, &probe).await
            } else {
                engine.capture_local_files(paths, &probe).await
            };
            match result {
                Ok(Some(rec)) => {
                    let mut result = capture_result(&engine, &rec);
                    if report_retained {
                        result["retained_paths"] = serde_json::json!(retained);
                    }
                    ok_str(result)
                }
                Ok(None) => ok_str(serde_json::json!({ "suppressed": true })),
                Err(e) => err_str(e.to_string()),
            }
        }) {
            Ok(resp) => resp,
            Err(e) => err_str(e),
        }
    }

    pub(super) fn cleanup_ios_clipboard_imports() -> String {
        let (engine, root_opt) = {
            let guard = lock_slot();
            let Some(mr) = guard.as_ref() else {
                return err_str("engine not started");
            };
            (mr.engine.clone(), mr.ios_clipboard_imports.clone())
        };
        let Some(root) = root_opt else {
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
        match engine.storage().with_local_source_paths(|referenced| {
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

        let (engine, imports_opt) = {
            let guard = lock_slot();
            let Some(mr) = guard.as_ref() else {
                return err_str("engine not started");
            };
            (mr.engine.clone(), mr.clipboard_imports.clone())
        };
        let Some(path) = imports_opt else {
            return err_str("no Android clipboard import directory");
        };
        let root = match fs::symlink_metadata(&path) {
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

        match engine.storage().with_local_source_paths(|referenced| {
            let mut removed = 0;
            for stage in stages {
                let Ok(files) = fs::read_dir(&stage) else {
                    continue;
                };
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

    #[cfg(any(target_os = "android", test))]
    pub(super) fn cached_image_component(item_id: &str, index: i32, max_bytes: i64) -> Option<Vec<u8>> {
        let id = Uuid::parse_str(item_id).ok()?;
        let limit = usize::try_from(max_bytes).ok()?.min(MAX_ANDROID_IMAGE_BYTES);
        with_engine(|engine| {
            workspace::require_visible(engine, id).ok()?;
            let rec = engine.storage().get_item(id).ok()??;
            let (hash, size) = match rec.primary_type {
                PasteType::Image if index == -1 => {
                    let rep = rec.representations.iter().find(|r| r.rep_type == PasteType::Image)?;
                    let Some(blob) = &rep.blob_ref else {
                        return rep.inline_data.as_ref().filter(|data| data.len() <= limit).cloned();
                    };
                    (blob.blob_hash, blob.total_size_bytes)
                }
                PasteType::File if index >= -1 => engine.file_component(&rec, index.max(0) as usize)?,
                _ => return None,
            };
            if size == 0 || size > limit as u64 {
                return None;
            }
            let bytes = engine.read_local_blob(hash, size).ok()??;
            workspace::require_visible(engine, id).ok()?;
            Some(bytes)
        }).ok()?
    }

    /// Constant-RAM streaming blob pull directly to `out_path` (safe for multi-GB files on mobile).
    pub fn pull_blob_to_file(item_id: String, out_path: String) -> String {
        pull_blob(item_id, out_path, false)
    }

    pub(super) fn pull_blob(item_id: String, out_path: String, stage_files: bool) -> String {
        on_runtime(move |engine| pull_item_blob(engine, item_id, out_path, stage_files))
            .unwrap_or_else(err_str)
    }

    pub(super) fn materialize_ios_item(item_id: String, out_path: String) -> String {
        pull_blob(item_id, out_path, true)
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
        if let Err(error) = workspace::require_visible(&engine, id) {
            return err_str(error);
        }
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

    pub fn item_text(item_id: &str) -> String {
        let Ok(id) = Uuid::parse_str(item_id) else {
            return err_str("invalid item_id");
        };
        on_runtime(move |engine| async move {
            if let Err(error) = workspace::require_visible(&engine, id) {
                return err_str(error);
            }
            let mut rec = match engine.storage().get_item(id) {
                Ok(Some(rec)) if !rec.is_deleted => rec,
                Ok(_) => return err_str("item not found"),
                Err(error) => return err_str(error.to_string()),
            };
            if let Err(error) = workspace::load_clip_text(&engine, &mut rec, true).await {
                return err_str(error);
            }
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
                return err_str("No complete text is available. Check the source device and try again.");
            }
            ok_str(serde_json::json!({ "text": plain, "html": html, "rtf_b64": rtf }))
        })
        .unwrap_or_else(err_str)
    }

    // -------------------------------------------------------------------------
    // Unlimited-Size Direct File Transfer (SendAnywhere / LocalSend)
    // -------------------------------------------------------------------------

    // Raw file pickers pass an array. Stored clips keep their IDs alongside the
    // staged paths so the engine can check Space access at the point of use.
    #[derive(Deserialize)]
    #[serde(untagged, deny_unknown_fields)]
    enum TransferSources {
        Files(Vec<PathBuf>),
        Clips { paths: Vec<PathBuf>, item_ids: Vec<Uuid> },
    }

    pub fn send_files(peer_id_hex: String, paths_json: String, note: Option<String>) -> String {
        let Ok(peer_id) = DeviceId::from_hex(peer_id_hex.trim()) else {
            return err_str("invalid peer device_id");
        };
        let sources: TransferSources = match serde_json::from_str(&paths_json) {
            Ok(v) => v,
            Err(e) => return err_str(format!("invalid paths json: {e}")),
        };
        let (paths, clips) = match sources {
            TransferSources::Files(paths) => (paths, None),
            TransferSources::Clips { paths, item_ids } => (paths, Some(item_ids)),
        };
        let mut attempt_id = None;
        match on_runtime(|eng| {
            let id = Uuid::now_v7();
            attempt_id = Some(id);
            async move { eng.send_files_with_id(id, peer_id, paths, note, clips).await }
        }) {
            Ok(Ok(snap)) => ok_str(transfer_to_json(&snap)),
            Ok(Err(e)) => err_str(e.to_string()),
            // No engine was available to start the worker. A retry is safe.
            Err(e) if attempt_id.is_none() => err_str(e),
            // The worker may have persisted the offer before the runtime stopped.
            Err(e) => serde_json::json!({
                "ok": false, "error": e, "unconfirmed": true, "attempt_id": attempt_id,
            }).to_string(),
        }
    }

    pub fn list_transfers() -> String {
        match with_engine(|engine| {
            let list: Vec<serde_json::Value> = engine
                .list_transfers()
                .iter()
                .map(|transfer| {
                    let mut json = transfer_to_json(transfer);
                    if transfer.status == unisync_core::TransferStatus::Failed {
                        json["needs_sources"] =
                            engine.transfer_needs_sources(transfer.transfer_id).into();
                    }
                    json
                })
                .collect();
            ok_str(list)
        }) {
            Ok(resp) => resp,
            Err(e) => err_str(e),
        }
    }

    pub fn accept_transfer(transfer_id: String, save_dir: Option<String>) -> String {
        let Ok(id) = Uuid::parse_str(transfer_id.trim()) else {
            return err_str("invalid transfer_id");
        };
        let dir = save_dir.filter(|s| !s.trim().is_empty()).map(PathBuf::from);
        match on_runtime(move |eng| async move { eng.accept_transfer(id, dir).await }) {
            Ok(Ok(snap)) => ok_str(transfer_to_json(&snap)),
            Ok(Err(e)) => err_str(e.to_string()),
            Err(e) => err_str(e),
        }
    }

    pub fn decline_transfer(transfer_id: String, reason: Option<String>) -> String {
        let Ok(id) = Uuid::parse_str(transfer_id.trim()) else {
            return err_str("invalid transfer_id");
        };
        match on_runtime(move |eng| async move { eng.decline_transfer(id, reason).await }) {
            Ok(Ok(())) => ok_str(serde_json::json!({ "declined": true })),
            Ok(Err(e)) => err_str(e.to_string()),
            Err(e) => err_str(e),
        }
    }

    pub fn cancel_transfer(transfer_id: String, reason: Option<String>) -> String {
        let Ok(id) = Uuid::parse_str(transfer_id.trim()) else {
            return err_str("invalid transfer_id");
        };
        match on_runtime(move |eng| async move { eng.cancel_transfer(id, reason).await }) {
            Ok(Ok(())) => ok_str(serde_json::json!({ "cancelled": true })),
            Ok(Err(e)) => err_str(e.to_string()),
            Err(e) => err_str(e),
        }
    }

    pub fn configure_transfers(auto_accept: bool, download_dir: Option<String>) -> String {
        let dir = download_dir
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from);
        match with_engine(|engine| {
            engine.set_transfer_config(auto_accept, dir);
            ok_str(serde_json::json!({ "updated": true }))
        }) {
            Ok(resp) => resp,
            Err(e) => err_str(e),
        }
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
        match run_async_or_standalone(fut) {
            Ok(Ok(info)) => ok_str(info),
            Ok(Err(e)) => err_str(e.to_string()),
            Err(e) => err_str(e),
        }
    }

    pub fn check_for_updates_current(feed_url: Option<String>) -> String {
        let target = UpdateTarget::current();
        check_for_updates(target.os, target.arch, feed_url)
    }

    pub fn download_verified_update(
        os: String,
        arch: String,
        feed_url: Option<String>,
        dest_dir: String,
    ) -> String {
        let Some(pub_key) = pinned_sparkle_public_key() else {
            return err_str(
                "Automatic updates are unavailable in this build. Download the latest release from GitHub.",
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
        match run_async_or_standalone(fut) {
            Ok(Ok(dl)) => ok_str(dl),
            Ok(Err(e)) => err_str(e.to_string()),
            Err(e) => err_str(e),
        }
    }

    pub fn download_verified_update_current(feed_url: Option<String>, dest_dir: String) -> String {
        let target = UpdateTarget::current();
        download_verified_update(target.os, target.arch, feed_url, dest_dir)
    }

    // -------------------------------------------------------------------------
    // Pairing, Mutations & Relay
    // -------------------------------------------------------------------------

    pub fn start_pairing(qr_mode: bool) -> String {
        let engine = lock_pairing().as_ref().and_then(Weak::upgrade);
        let Some(engine) = engine else {
            return err_str("engine not started");
        };
        let (mode, ttl) = if qr_mode {
            (PairingMode::QrSecret, DEFAULT_QR_PAIRING_TTL_SECS)
        } else {
            (PairingMode::Pin6, DEFAULT_PIN_PAIRING_TTL_SECS)
        };
        match engine.offer_pairing(mode, ttl) {
            Ok(o) => {
                let profile = engine.local_profile();
                let listen_addr = profile
                    .endpoints
                    .iter()
                    .min_by_key(|ep| {
                        let name = ep.interface_name.as_deref().unwrap_or_default();
                        !(name.starts_with("wlan")
                            || name.starts_with("eth")
                            || name.starts_with("en"))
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
        let engine = lock_pairing().as_ref().and_then(Weak::upgrade);
        if let Some(engine) = engine {
            engine.cancel_pairing_acceptor(Some(PairingMode::Pin6));
        }
    }

    pub(super) fn offer_ios_pin() -> String {
        let engine = lock_pairing().as_ref().and_then(Weak::upgrade);
        let Some(engine) = engine else {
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
        match engine.offer_pairing(PairingMode::Pin6, DEFAULT_PIN_PAIRING_TTL_SECS) {
            Ok(offer) => ok_str(serde_json::json!({
                "pin": offer.pin6,
                "address": address,
                "expires_at_ms": offer.expires_at_ms,
            })),
            Err(error) => err_str(error.to_string()),
        }
    }

    pub fn pair_with_pin_auto(target: String, pin: String) -> String {
        join_with_pin(target, pin, unisync_core::JoinConsent::default())
    }

    pub fn join_with_pin(target: String, pin: String, consent: unisync_core::JoinConsent) -> String {
        let target = target.trim();
        if target.is_empty() || pin.len() != 6 || !pin.bytes().all(|b| b.is_ascii_digit()) {
            return err_str("Enter the invitation address and six-digit PIN.");
        }
        let target = target.to_owned();
        match on_runtime(move |engine| async move {
            engine
                .join_with_pin(&target, &pin, None, consent)
                .await
        }) {
            Ok(Ok(peer)) => ok_str(serde_json::json!({
                "peer_name": peer.device_name,
                "peer_id": peer.device_id.to_hex(),
            })),
            Ok(Err(error)) => err_str(error.to_string()),
            Err(error) => err_str(error),
        }
    }

    pub(super) fn join_ios_pin(target: String, pin: String) -> String {
        pair_with_pin_auto(target, pin)
    }

    pub fn request_nearby_pairing(device_id: String) -> String {
        let Ok(id) = DeviceId::from_hex(&device_id) else {
            return err_str("invalid device_id");
        };
        match on_runtime(move |engine| async move { engine.request_nearby_pairing(id).await }) {
            Ok(Ok(peer)) => ok_str(serde_json::json!({ "peer_name": peer.device_name })),
            Ok(Err(error)) => err_str(error.to_string()),
            Err(e) => err_str(e),
        }
    }

    pub fn respond_to_nearby_pairing(request_id: String, approve: bool) -> String {
        let Ok(id) = Uuid::parse_str(&request_id) else {
            return err_str("invalid request_id");
        };
        match with_engine(
            |engine| match engine.respond_to_nearby_pairing(id, approve) {
                Ok(()) => ok_str(serde_json::json!({ "responded": true })),
                Err(error) => err_str(error.to_string()),
            },
        ) {
            Ok(resp) => resp,
            Err(e) => err_str(e),
        }
    }

    pub fn pair_with_pin(addr: String, pin: String) -> String {
        let trimmed = addr.trim().to_string();
        match on_runtime(move |eng| async move {
            if let Ok(sock) = trimmed.parse::<SocketAddr>() {
                eng.pair_with_pin(sock, &pin).await
            } else {
                eng.pair_with_iroh_pin(&trimmed, &pin).await
            }
        }) {
            Ok(Ok(peer)) => ok_str(serde_json::json!({
                "peer_name": peer.device_name,
                "peer_id": peer.device_id.to_hex(),
            })),
            Ok(Err(e)) => err_str(e.to_string()),
            Err(e) => err_str(e),
        }
    }

    /// Names the device in a pairing link and says whether joining leaves the current Circle.
    /// An empty `uri` stands for a PIN.
    pub fn pairing_join_details(uri: String) -> String {
        let uri = Some(uri.trim()).filter(|uri| !uri.is_empty());
        match with_engine(|engine| engine.pairing_join_details(uri)) {
            Ok(Ok(details)) => ok_str(details),
            Ok(Err(error)) => err_str(error.to_string()),
            Err(error) => err_str(error),
        }
    }

    pub fn pair_with_qr(uri: String) -> String {
        join_with_qr(uri, unisync_core::JoinConsent::default())
    }

    pub fn join_with_qr(uri: String, consent: unisync_core::JoinConsent) -> String {
        match on_runtime(move |eng| async move {
            eng.join_with_qr_uri(uri.trim(), consent).await
        }) {
            Ok(Ok(peer)) => ok_str(serde_json::json!({
                "peer_name": peer.device_name,
                "peer_id": peer.device_id.to_hex(),
            })),
            Ok(Err(e)) => err_str(e.to_string()),
            Err(e) => err_str(e),
        }
    }

    pub fn delete_item(item_id: String, local_only: bool) -> String {
        let Ok(id) = Uuid::parse_str(&item_id) else {
            return err_str("invalid uuid");
        };
        match on_runtime(move |eng| async move {
            workspace::require_visible(&eng, id).map_err(unisync_core::EngineError::State)?;
            eng.delete_item(id, local_only).await
        }) {
            Ok(Ok(changed)) => ok_str(serde_json::json!({ "deleted": changed })),
            Ok(Err(e)) => err_str(e.to_string()),
            Err(e) => err_str(e),
        }
    }

    pub fn restore_item(item_id: String) -> String {
        let Ok(id) = Uuid::parse_str(&item_id) else {
            return err_str("invalid uuid");
        };
        match on_runtime(move |eng| async move {
            if !eng.item_in_active_space(id)? {
                return Err(unisync_core::EngineError::State("Item unavailable in the current Space".into()));
            }
            eng.restore_item(id).await
        }) {
            Ok(Ok(changed)) => ok_str(serde_json::json!({ "restored": changed })),
            Ok(Err(e)) => err_str(e.to_string()),
            Err(e) => err_str(e),
        }
    }

    pub fn promote_item(item_id: String) -> String {
        let Ok(id) = Uuid::parse_str(&item_id) else {
            return err_str("invalid uuid");
        };
        match on_runtime(move |eng| async move {
            if workspace::require_visible(&eng, id).is_err() {
                return Ok(None);
            }
            let promoted = eng.promote_item(id).await?;
            Ok::<_, unisync_core::EngineError>(promoted.map(|rec| record_to_json(&eng, &rec)))
        }) {
            Ok(Ok(Some(item))) => ok_str(serde_json::json!({ "promoted": true, "item": item })),
            Ok(Ok(None)) => {
                ok_str(serde_json::json!({ "promoted": false, "item": serde_json::Value::Null }))
            }
            Ok(Err(e)) => err_str(e.to_string()),
            Err(e) => err_str(e),
        }
    }

    pub fn edit_text(item_id: String, new_text: String, new_html: Option<String>) -> String {
        let Ok(id) = Uuid::parse_str(&item_id) else {
            return err_str("invalid uuid");
        };
        match on_runtime(move |eng| async move {
            workspace::require_visible(&eng, id).map_err(unisync_core::EngineError::State)?;
            eng.edit_text(id, new_text, new_html).await
        }) {
            Ok(Ok(changed)) => ok_str(serde_json::json!({ "edited": changed })),
            Ok(Err(e)) => err_str(e.to_string()),
            Err(e) => err_str(e),
        }
    }

    pub fn set_tags(item_id: String, tags_json: String) -> String {
        let Ok(id) = Uuid::parse_str(&item_id) else {
            return err_str("invalid uuid");
        };
        let tags: Vec<String> = match serde_json::from_str(&tags_json) {
            Ok(v) => v,
            Err(e) => return err_str(format!("invalid tags json: {e}")),
        };
        match on_runtime(move |eng| async move {
            workspace::require_visible(&eng, id).map_err(unisync_core::EngineError::State)?;
            eng.set_tags(id, tags).await
        }) {
            Ok(Ok(changed)) => ok_str(serde_json::json!({ "updated": changed })),
            Ok(Err(e)) => err_str(e.to_string()),
            Err(e) => err_str(e),
        }
    }

    pub fn set_ocr_text(item_id: String, ocr_text: String) -> String {
        let Ok(id) = Uuid::parse_str(&item_id) else {
            return err_str("invalid uuid");
        };
        match on_runtime(move |eng| async move {
            workspace::require_visible(&eng, id).map_err(unisync_core::EngineError::State)?;
            eng.set_ocr_text(id, ocr_text).await
        }) {
            Ok(Ok(changed)) => ok_str(serde_json::json!({ "updated": changed })),
            Ok(Err(e)) => err_str(e.to_string()),
            Err(e) => err_str(e),
        }
    }

    pub fn set_device_name(device_name: String) -> String {
        let clean = match unisync_protocol::validate_device_name(&device_name) {
            Ok(valid) => valid,
            Err(e) => return err_str(e.to_string()),
        };
        match on_runtime(move |engine| async move { engine.update_device_name_async(clean).await })
        {
            Ok(Ok(updated)) => ok_str(serde_json::json!({ "device_name": updated })),
            Ok(Err(e)) => err_str(e.to_string()),
            Err(e) => err_str(e),
        }
    }

    pub fn set_pinned(item_id: String, pinned: bool) -> String {
        let Ok(id) = Uuid::parse_str(&item_id) else {
            return err_str("invalid uuid");
        };
        match on_runtime(move |eng| async move {
            workspace::require_visible(&eng, id).map_err(unisync_core::EngineError::State)?;
            eng.set_pinned(id, pinned).await
        }) {
            Ok(Ok(changed)) => ok_str(serde_json::json!({ "pinned": pinned, "changed": changed })),
            Ok(Err(e)) => err_str(e.to_string()),
            Err(e) => err_str(e),
        }
    }

    pub fn revoke_device(device_id: String, reason: String) -> String {
        let Ok(id) = DeviceId::from_hex(&device_id) else {
            return err_str("invalid device_id");
        };
        match on_runtime(move |eng| async move { eng.revoke_device(id, reason).await }) {
            Ok(Ok(())) => ok_str(serde_json::json!({ "revoked": device_id })),
            Ok(Err(e)) => err_str(e.to_string()),
            Err(e) => err_str(e),
        }
    }

    pub fn configure_relay(url: Option<String>, token: Option<String>) -> String {
        let url = url.filter(|s| !s.trim().is_empty());
        let token = token.filter(|s| !s.trim().is_empty());
        let warning = url.as_deref().and_then(unisync_core::insecure_relay_reason);
        match with_engine(|engine| {
            engine.configure_relay(url, token);
            // The apps also call this with their saved address, so it is applied either way.
            ok_str(serde_json::json!({ "updated": true, "warning": warning }))
        }) {
            Ok(resp) => resp,
            Err(e) => err_str(e),
        }
    }

    // -------------------------------------------------------------------------
    // Ephemeral Cross-Device OTP Bridge & Smart Views
    // -------------------------------------------------------------------------

    pub fn capture_otp(input_json: String) -> String {
        let input: OtpCaptureInput = match serde_json::from_str(&input_json) {
            Ok(v) => v,
            Err(e) => return err_str(format!("invalid otp capture input json: {e}")),
        };
        match on_runtime(move |engine| async move {
            match engine.capture_otp(input).await {
                Ok(Some(rec)) => ok_str(record_to_json(&engine, &rec)),
                Ok(None) => ok_str(serde_json::Value::Null),
                Err(e) => err_str(e.to_string()),
            }
        }) {
            Ok(resp) => resp,
            Err(e) => err_str(e),
        }
    }

    pub fn consume_otp(item_id: String, burn: bool) -> String {
        let Ok(id) = Uuid::parse_str(item_id.trim()) else {
            return err_str("invalid item_id");
        };
        match on_runtime(move |engine| async move {
            workspace::require_visible(&engine, id)?;
            let changed = engine
                .consume_otp(id, burn)
                .await
                .map_err(|e| e.to_string())?;
            // Copied text can be kept although burning was asked for, so report what happened.
            let kept = engine
                .storage()
                .get_item(id)
                .map_err(|e| e.to_string())?
                .is_some_and(|record| !record.is_deleted);
            Ok::<_, String>((changed, !kept))
        }) {
            Ok(Ok((changed, burned))) => {
                ok_str(serde_json::json!({ "consumed": changed, "burned": burned }))
            }
            Ok(Err(e)) => err_str(e.to_string()),
            Err(e) => err_str(e),
        }
    }

    pub fn dismiss_otp(item_id: String, suppress_sender: bool) -> String {
        let Ok(id) = Uuid::parse_str(item_id.trim()) else {
            return err_str("invalid item_id");
        };
        match on_runtime(move |engine| async move {
            workspace::require_visible(&engine, id).map_err(unisync_core::EngineError::State)?;
            engine.dismiss_otp(id, suppress_sender).await
        })
        {
            Ok(Ok(changed)) => ok_str(serde_json::json!({
                "dismissed": changed,
                "suppressed": suppress_sender
            })),
            Ok(Err(e)) => err_str(e.to_string()),
            Err(e) => err_str(e),
        }
    }

    pub fn list_active_otps() -> String {
        match with_engine(|engine| match engine.list_active_otps() {
            Ok(mut items) => {
                items.retain(|item| workspace::require_visible(engine, item.id).is_ok());
                let list: Vec<serde_json::Value> =
                    items.iter().map(|r| record_to_json(engine, r)).collect();
                ok_str(list)
            }
            Err(e) => err_str(e.to_string()),
        }) {
            Ok(resp) => resp,
            Err(e) => err_str(e),
        }
    }

    pub fn get_otp_config() -> String {
        match with_engine(|engine| ok_str(engine.otp_config())) {
            Ok(resp) => resp,
            Err(e) => err_str(e),
        }
    }

    pub fn set_otp_config(config_json: String) -> String {
        let cfg: OtpConfig = match serde_json::from_str(&config_json) {
            Ok(v) => v,
            Err(e) => return err_str(format!("invalid otp config json: {e}")),
        };
        match with_engine(|engine| match engine.set_otp_config(cfg) {
            Ok(saved) => ok_str(saved),
            Err(e) => err_str(e.to_string()),
        }) {
            Ok(resp) => resp,
            Err(e) => err_str(e),
        }
    }

    pub fn smart_lens_counts() -> String {
        match with_engine(|engine| {
            match engine
                .storage()
                .count_summary_in_space(workspace::scope(engine))
            {
                Ok(counts) => ok_str(counts.by_smart_lens),
                Err(e) => err_str(e.to_string()),
            }
        }) {
            Ok(resp) => resp,
            Err(e) => err_str(e),
        }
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

enum CStrInput {
    Null,
    InvalidUtf8,
    Valid(String),
}

unsafe fn read_c_str(ptr: *const c_char) -> CStrInput {
    if ptr.is_null() {
        return CStrInput::Null;
    }
    match CStr::from_ptr(ptr).to_str() {
        Ok(s) => CStrInput::Valid(s.to_owned()),
        Err(_) => CStrInput::InvalidUtf8,
    }
}

unsafe fn required_c_str(ptr: *const c_char, name: &str) -> Result<String, String> {
    match read_c_str(ptr) {
        CStrInput::Valid(s) => Ok(s),
        CStrInput::Null => Err(format!("missing required parameter: {name}")),
        CStrInput::InvalidUtf8 => Err(format!("invalid UTF-8 in parameter: {name}")),
    }
}

unsafe fn optional_c_str(ptr: *const c_char, name: &str) -> Result<Option<String>, String> {
    match read_c_str(ptr) {
        CStrInput::Valid(s) => Ok(Some(s)),
        CStrInput::Null => Ok(None),
        CStrInput::InvalidUtf8 => Err(format!("invalid UTF-8 in parameter: {name}")),
    }
}

/// Frees a JSON string previously returned by any `unisync_ffi_*` or `unisync_ios_*` function.
///
/// # Safety
/// `ptr` must either be null or a pointer returned by this library that has not yet been freed.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_free_string(ptr: *mut c_char) {
    ffi_void_guard(|| {
        if !ptr.is_null() {
            let _ = CString::from_raw(ptr);
        }
    });
}

/// Registers (or clears when all callbacks are NULL) a hardware Keychain [`SecretVault`]
/// backed by C-ABI load/save/free callbacks (used by iOS `SharedKeychainVault`).
///
/// # Safety
/// Every non-null callback pointer must remain valid until `unisync_ffi_stop_engine` completes
/// or a subsequent call replaces/clears the registered vault.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_register_keychain_vault(
    load_cb: Option<KeychainLoadCallback>,
    save_cb: Option<KeychainSaveCallback>,
    free_cb: Option<KeychainFreeCallback>,
) -> *mut c_char {
    into_c_string(ffi_guard(|| match (load_cb, save_cb, free_cb) {
        (None, None, None) => {
            register_secret_vault(None);
            ok_str(serde_json::json!({ "registered": false }))
        }
        (Some(load_cb), Some(save_cb), Some(free_cb)) => {
            register_secret_vault(Some(Arc::new(CKeychainSecretVault {
                load_cb,
                save_cb,
                free_cb,
            })));
            ok_str(serde_json::json!({ "registered": true }))
        }
        _ => err_str("all keychain vault callbacks (load, save, free) must be provided"),
    }))
}

/// Starts the iOS engine on the default QUIC port.
///
/// # Safety
/// `data_dir` and `device_name` must be null or valid NUL-terminated UTF-8 C strings.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_start_engine(
    data_dir: *const c_char,
    device_name: *const c_char,
) -> *mut c_char {
    unisync_ffi_start_ios_with_options(data_dir, device_name, 0, None, false)
}

/// Starts the iOS engine on `port` without an event callback.
///
/// # Safety
/// `data_dir` and `device_name` must be null or valid NUL-terminated UTF-8 C strings.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_start_ios(
    data_dir: *const c_char,
    device_name: *const c_char,
    port: u16,
) -> *mut c_char {
    unisync_ffi_start_ios_with_options(data_dir, device_name, port, None, false)
}

/// Starts the iOS engine on `port` with an optional native event callback.
///
/// # Safety
/// `data_dir` and `device_name` must be null or valid NUL-terminated UTF-8 C strings.
/// `callback`, if non-null, must remain valid until `unisync_ffi_stop_engine` completes.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_start_ios_with_events(
    data_dir: *const c_char,
    device_name: *const c_char,
    port: u16,
    callback: Option<IosEventCallback>,
) -> *mut c_char {
    unisync_ffi_start_ios_with_options(data_dir, device_name, port, callback, false)
}

/// Starts the iOS engine with an explicit `low_memory` runtime mode for iOS extensions.
///
/// # Safety
/// `data_dir` and `device_name` must be null or valid NUL-terminated UTF-8 C strings.
/// `callback`, if non-null, must remain valid until `unisync_ffi_stop_engine` completes.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_start_ios_with_options(
    data_dir: *const c_char,
    device_name: *const c_char,
    port: u16,
    callback: Option<IosEventCallback>,
    low_memory: bool,
) -> *mut c_char {
    into_c_string(ffi_guard(|| {
        let dir = match required_c_str(data_dir, "data_dir") {
            Ok(v) => v,
            Err(e) => return err_str(e),
        };
        let name = match optional_c_str(device_name, "device_name") {
            Ok(Some(v)) if !v.trim().is_empty() => v,
            Ok(_) => "iPhone".into(),
            Err(e) => return err_str(e),
        };
        core_bridge::start_engine_with_options(
            dir,
            name,
            PlatformKind::Ios,
            port,
            None,
            None,
            callback,
            low_memory,
        )
    }))
}

#[no_mangle]
pub extern "C" fn unisync_ffi_stop_engine() -> *mut c_char {
    into_c_string(ffi_guard(core_bridge::stop_engine))
}

#[no_mangle]
pub extern "C" fn unisync_ffi_get_status() -> *mut c_char {
    into_c_string(ffi_guard(core_bridge::get_status))
}

#[no_mangle]
pub extern "C" fn unisync_ios_get_clipboard_download_policy() -> *mut c_char {
    into_c_string(ffi_guard(core_bridge::get_clipboard_download_policy))
}

/// Updates the local or Circle-wide clipboard download policy.
///
/// # Safety
/// `mode` must be a valid NUL-terminated UTF-8 C string (`"off"`, `"text_only"`, or `"size_limit"`).
#[no_mangle]
pub unsafe extern "C" fn unisync_ios_set_clipboard_download_policy(
    mode: *const c_char,
    limit_bytes: u64,
    apply_to_circle: bool,
) -> *mut c_char {
    into_c_string(ffi_guard(|| match required_c_str(mode, "mode") {
        Ok(m) => core_bridge::set_clipboard_download_policy(m, limit_bytes, apply_to_circle),
        Err(e) => err_str(e),
    }))
}

/// Downloads and pins a clipboard attachment for persistent offline access.
///
/// # Safety
/// `id` must be a valid NUL-terminated UTF-8 UUID string.
#[no_mangle]
pub unsafe extern "C" fn unisync_ios_keep_clipboard_item_offline(id: *const c_char) -> *mut c_char {
    into_c_string(ffi_guard(|| match required_c_str(id, "id") {
        Ok(v) => core_bridge::keep_clipboard_item_offline(v),
        Err(e) => err_str(e),
    }))
}

/// Returns the device IDs that have acknowledged durable replication of `id`.
///
/// # Safety
/// `id` must be a valid NUL-terminated UTF-8 UUID string.
#[no_mangle]
pub unsafe extern "C" fn unisync_ios_clipboard_delivery_status(id: *const c_char) -> *mut c_char {
    into_c_string(ffi_guard(|| match required_c_str(id, "id") {
        Ok(v) => core_bridge::clipboard_delivery_status(v),
        Err(e) => err_str(e),
    }))
}

/// Rebases local clipboard source paths from `legacy_path` to `shared_path` while stopped.
///
/// # Safety
/// `legacy_path` and `shared_path` must be valid NUL-terminated UTF-8 absolute path strings.
#[no_mangle]
pub unsafe extern "C" fn unisync_ios_rebase_clipboard_paths(
    legacy_path: *const c_char,
    shared_path: *const c_char,
) -> *mut c_char {
    into_c_string(ffi_guard(|| {
        let legacy = match required_c_str(legacy_path, "legacy_path") {
            Ok(v) => PathBuf::from(v),
            Err(e) => return err_str(e),
        };
        let shared = match required_c_str(shared_path, "shared_path") {
            Ok(v) => PathBuf::from(v),
            Err(e) => return err_str(e),
        };
        core_bridge::rebase_ios_clipboard_paths(legacy, shared)
    }))
}

#[no_mangle]
pub extern "C" fn unisync_ffi_refresh_connectivity() -> *mut c_char {
    into_c_string(ffi_guard(core_bridge::refresh_connectivity))
}

/// Dispatches an allowlisted mobile workspace operation.
///
/// # Safety
/// Both pointers must be valid NUL-terminated UTF-8 C strings.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_workspace(
    operation: *const c_char,
    args: *const c_char,
) -> *mut c_char {
    into_c_string(ffi_guard(|| {
        match (
            required_c_str(operation, "operation"),
            required_c_str(args, "arguments"),
        ) {
            (Ok(op), Ok(json)) => core_bridge::workspace_request(op, json),
            _ => err_str("Invalid workspace request"),
        }
    }))
}

/// Searches encrypted clipboard history.
///
/// # Safety
/// `query` must be null or a valid NUL-terminated UTF-8 C string.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_search_items(
    query: *const c_char,
    pinned_only: bool,
    limit: u32,
) -> *mut c_char {
    into_c_string(ffi_guard(|| match optional_c_str(query, "query") {
        Ok(q) => core_bridge::search_items(q, pinned_only, limit),
        Err(e) => err_str(e),
    }))
}

/// Alias for `unisync_ffi_search_items`.
///
/// # Safety
/// `query` must be null or a valid NUL-terminated UTF-8 C string.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_search(
    query: *const c_char,
    pinned_only: bool,
    limit: u32,
) -> *mut c_char {
    unisync_ffi_search_items(query, pinned_only, limit)
}

/// Captures plain text with optional HTML and source application name.
///
/// # Safety
/// `text`, `html`, and `source_app` must be null or valid NUL-terminated UTF-8 C strings.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_capture_text(
    text: *const c_char,
    html: *const c_char,
    source_app: *const c_char,
) -> *mut c_char {
    into_c_string(ffi_guard(|| {
        let txt = match required_c_str(text, "text") {
            Ok(v) => v,
            Err(e) => return err_str(e),
        };
        let h = match optional_c_str(html, "html") {
            Ok(v) => v,
            Err(e) => return err_str(e),
        };
        let src = match optional_c_str(source_app, "source_app") {
            Ok(v) => v,
            Err(e) => return err_str(e),
        };
        core_bridge::capture_text(txt, h, src, false)
    }))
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

fn from_c_json<T: serde::de::DeserializeOwned>(input: &str) -> Result<T, String> {
    serde_json::from_str(input).map_err(|error| format!("Invalid clipboard metadata: {error}"))
}

/// Captures rich iOS clipboard text representations from JSON metadata.
///
/// # Safety
/// `input_json` must be a valid NUL-terminated UTF-8 JSON C string.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_capture_ios_text(input_json: *const c_char) -> *mut c_char {
    into_c_string(ffi_guard(|| {
        let raw = match required_c_str(input_json, "input_json") {
            Ok(v) => v,
            Err(e) => return err_str(e),
        };
        let input: IosTextInput = match from_c_json(&raw) {
            Ok(input) => input,
            Err(error) => return err_str(error),
        };
        let rtf = match input.rtf.map(|rtf| B64.decode(rtf)).transpose() {
            Ok(rtf) => rtf,
            Err(_) => return err_str("Invalid rich text representation."),
        };
        core_bridge::capture_text_representations(
            input.text,
            input.html,
            rtf,
            Some("iOS".into()),
            false,
            input.formats,
            false,
        )
    }))
}

/// Captures raw iOS clipboard image bytes with JSON metadata.
///
/// # Safety
/// `bytes` must be valid for reads of `size` bytes, and `input_json` must be a valid NUL-terminated UTF-8 JSON string.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_capture_ios_image(
    bytes: *const u8,
    size: usize,
    input_json: *const c_char,
) -> *mut c_char {
    into_c_string(ffi_guard(|| {
        if bytes.is_null() || size == 0 || size > MAX_FFI_IMAGE_BYTES {
            return err_str("Invalid image bytes.");
        }
        let raw = match required_c_str(input_json, "input_json") {
            Ok(v) => v,
            Err(e) => return err_str(e),
        };
        let input: IosImageInput = match from_c_json(&raw) {
            Ok(input) => input,
            Err(error) => return err_str(error),
        };
        let thumbnail = match input.thumbnail.map(|value| B64.decode(value)).transpose() {
            Ok(thumbnail) => thumbnail,
            Err(_) => return err_str("Invalid thumbnail."),
        };
        let slice = std::slice::from_raw_parts(bytes, size).to_vec();
        core_bridge::capture_image_representations(
            slice,
            input.mime_type,
            Some("iOS".into()),
            thumbnail,
            input.formats,
            false,
        )
    }))
}

/// Captures staged iOS clipboard files from JSON metadata.
///
/// # Safety
/// `input_json` must be a valid NUL-terminated UTF-8 JSON string.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_capture_ios_files(input_json: *const c_char) -> *mut c_char {
    into_c_string(ffi_guard(|| {
        let raw = match required_c_str(input_json, "input_json") {
            Ok(v) => v,
            Err(e) => return err_str(e),
        };
        let input: IosFilesInput = match from_c_json(&raw) {
            Ok(input) => input,
            Err(error) => return err_str(error),
        };
        core_bridge::capture_files_with_formats(
            input.paths,
            Some("iOS".into()),
            false,
            input.formats,
            false,
        )
    }))
}

#[no_mangle]
pub extern "C" fn unisync_ffi_cleanup_ios_clipboard_imports() -> *mut c_char {
    into_c_string(ffi_guard(core_bridge::cleanup_ios_clipboard_imports))
}

/// Returns the full plain text, HTML, and base64 RTF representations for `item_id`.
///
/// # Safety
/// `item_id` must be a valid NUL-terminated UTF-8 UUID string.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_item_text(item_id: *const c_char) -> *mut c_char {
    into_c_string(ffi_guard(|| match required_c_str(item_id, "item_id") {
        Ok(id) => core_bridge::item_text(&id),
        Err(e) => err_str(e),
    }))
}

/// Materializes an item's binary blob or file bundle to `out_path`.
/// For file records, `out_path` is a staging directory; for images it is a destination file.
///
/// # Safety
/// `item_id` and `out_path` must be valid NUL-terminated UTF-8 strings.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_materialize_item(
    item_id: *const c_char,
    out_path: *const c_char,
) -> *mut c_char {
    into_c_string(ffi_guard(|| {
        let id = match required_c_str(item_id, "item_id") {
            Ok(v) => v,
            Err(e) => return err_str(e),
        };
        let out = match required_c_str(out_path, "out_path") {
            Ok(v) => v,
            Err(e) => return err_str(e),
        };
        core_bridge::materialize_ios_item(id, out)
    }))
}

/// Pins or unpins a clipboard item across the Circle.
///
/// # Safety
/// `item_id` must be a valid NUL-terminated UTF-8 UUID string.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_set_pinned(
    item_id: *const c_char,
    pinned: bool,
) -> *mut c_char {
    into_c_string(ffi_guard(|| match required_c_str(item_id, "item_id") {
        Ok(id) => core_bridge::set_pinned(id, pinned),
        Err(e) => err_str(e),
    }))
}

/// Deletes a clipboard item across the Circle (or locally only when `local_only` is true).
///
/// # Safety
/// `item_id` must be a valid NUL-terminated UTF-8 UUID string.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_delete_item(
    item_id: *const c_char,
    local_only: bool,
) -> *mut c_char {
    into_c_string(ffi_guard(|| match required_c_str(item_id, "item_id") {
        Ok(id) => core_bridge::delete_item(id, local_only),
        Err(e) => err_str(e),
    }))
}

/// Restores a recently deleted clipboard item (60s undo window).
///
/// # Safety
/// `item_id` must be a valid NUL-terminated UTF-8 UUID string.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_restore_item(item_id: *const c_char) -> *mut c_char {
    into_c_string(ffi_guard(|| match required_c_str(item_id, "item_id") {
        Ok(id) => core_bridge::restore_item(id),
        Err(e) => err_str(e),
    }))
}

/// Promotes an existing clipboard item to the top of history after an in-app re-copy
/// and broadcasts the recency bump across the Circle.
///
/// # Safety
/// `item_id` must be a valid NUL-terminated UTF-8 UUID string.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_promote_item(item_id: *const c_char) -> *mut c_char {
    into_c_string(ffi_guard(|| match required_c_str(item_id, "item_id") {
        Ok(id) => core_bridge::promote_item(id),
        Err(e) => err_str(e),
    }))
}

/// Edits the text (and optional HTML) content of a clipboard item across the Circle.
///
/// # Safety
/// `item_id` and `new_text` must be valid NUL-terminated UTF-8 strings; `new_html` may be null.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_edit_text(
    item_id: *const c_char,
    new_text: *const c_char,
    new_html: *const c_char,
) -> *mut c_char {
    into_c_string(ffi_guard(|| {
        let id = match required_c_str(item_id, "item_id") {
            Ok(v) => v,
            Err(e) => return err_str(e),
        };
        let text = match required_c_str(new_text, "new_text") {
            Ok(v) => v,
            Err(e) => return err_str(e),
        };
        let html = match optional_c_str(new_html, "new_html") {
            Ok(v) => v,
            Err(e) => return err_str(e),
        };
        core_bridge::edit_text(id, text, html)
    }))
}

/// Replaces tags on a clipboard item across the Circle (`tags_json` is a JSON string array).
///
/// # Safety
/// `item_id` and `tags_json` must be valid NUL-terminated UTF-8 strings.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_set_tags(
    item_id: *const c_char,
    tags_json: *const c_char,
) -> *mut c_char {
    into_c_string(ffi_guard(|| {
        let id = match required_c_str(item_id, "item_id") {
            Ok(v) => v,
            Err(e) => return err_str(e),
        };
        let tags = match required_c_str(tags_json, "tags_json") {
            Ok(v) => v,
            Err(e) => return err_str(e),
        };
        core_bridge::set_tags(id, tags)
    }))
}

/// Stores extracted OCR text on an image clipboard item across the Circle.
///
/// # Safety
/// `item_id` and `ocr_text` must be valid NUL-terminated UTF-8 strings.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_set_ocr_text(
    item_id: *const c_char,
    ocr_text: *const c_char,
) -> *mut c_char {
    into_c_string(ffi_guard(|| {
        let id = match required_c_str(item_id, "item_id") {
            Ok(v) => v,
            Err(e) => return err_str(e),
        };
        let text = match required_c_str(ocr_text, "ocr_text") {
            Ok(v) => v,
            Err(e) => return err_str(e),
        };
        core_bridge::set_ocr_text(id, text)
    }))
}

/// Updates this device's display name announced to Circle peers.
///
/// # Safety
/// `device_name` must be a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_set_device_name(device_name: *const c_char) -> *mut c_char {
    into_c_string(ffi_guard(|| {
        match required_c_str(device_name, "device_name") {
            Ok(name) => core_bridge::set_device_name(name),
            Err(e) => err_str(e),
        }
    }))
}

#[no_mangle]
pub extern "C" fn unisync_ffi_start_pairing(qr_mode: bool) -> *mut c_char {
    into_c_string(ffi_guard(|| core_bridge::start_pairing(qr_mode)))
}

#[no_mangle]
pub extern "C" fn unisync_ffi_offer_ios_pin() -> *mut c_char {
    into_c_string(ffi_guard(core_bridge::offer_ios_pin))
}

#[no_mangle]
pub extern "C" fn unisync_ffi_cancel_ios_pin() {
    ffi_void_guard(core_bridge::cancel_pin_pairing);
}

/// Joins an existing Circle via address/NodeId and 6-digit SPAKE2 PIN.
///
/// # Safety
/// `address` and `pin` must be valid NUL-terminated UTF-8 strings.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_join_ios_pin(
    address: *const c_char,
    pin: *const c_char,
) -> *mut c_char {
    into_c_string(ffi_guard(|| {
        let addr = match required_c_str(address, "address") {
            Ok(v) => v,
            Err(e) => return err_str(e),
        };
        let code = match required_c_str(pin, "pin") {
            Ok(v) => v,
            Err(e) => return err_str(e),
        };
        core_bridge::join_ios_pin(addr, code)
    }))
}

/// Joins an existing Circle using a `unisync://pair/v1/...` QR URI.
///
/// # Safety
/// `uri` must be a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_pair_with_qr(uri: *const c_char) -> *mut c_char {
    into_c_string(ffi_guard(|| match required_c_str(uri, "uri") {
        Ok(u) => core_bridge::pair_with_qr(u),
        Err(e) => err_str(e),
    }))
}

/// Describes a pairing link before joining: `device_name` (null if it cannot be shown),
/// `expired`, `leaves_circle`, `other_circle_members`, and `circle` to pass back when joining.
/// Use an empty string for a PIN. Contacts no device.
///
/// # Safety
/// `uri` must be a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_pairing_join_details(uri: *const c_char) -> *mut c_char {
    into_c_string(ffi_guard(|| match required_c_str(uri, "uri") {
        Ok(u) => core_bridge::pairing_join_details(u),
        Err(e) => err_str(e),
    }))
}

/// Joins with an address/NodeId and PIN. `replace_circle` must be the user's own decision to
/// leave a Circle that has other devices; without it such a join fails. `circle` is the value from
/// `unisync_ffi_pairing_join_details` that the user saw. If the Circle has changed since, nothing
/// is saved and the call fails. With null, the Circle at the start of the call is used.
///
/// # Safety
/// `address` and `pin` must be valid NUL-terminated UTF-8 strings; `circle` may be null.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_join_with_pin(
    address: *const c_char,
    pin: *const c_char,
    replace_circle: bool,
    circle: *const c_char,
) -> *mut c_char {
    into_c_string(ffi_guard(|| {
        let consent = match join_consent(replace_circle, circle) {
            Ok(consent) => consent,
            Err(e) => return err_str(e),
        };
        match (required_c_str(address, "address"), required_c_str(pin, "pin")) {
            (Ok(address), Ok(pin)) => core_bridge::join_with_pin(address, pin, consent),
            (Err(e), _) | (_, Err(e)) => err_str(e),
        }
    }))
}

/// Joins with a `unisync://pair/v1/...` link. See [`unisync_ffi_join_with_pin`].
///
/// # Safety
/// `uri` must be a valid NUL-terminated UTF-8 string; `circle` may be null.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_join_with_qr(
    uri: *const c_char,
    replace_circle: bool,
    circle: *const c_char,
) -> *mut c_char {
    into_c_string(ffi_guard(|| {
        match (required_c_str(uri, "uri"), join_consent(replace_circle, circle)) {
            (Ok(uri), Ok(consent)) => core_bridge::join_with_qr(uri, consent),
            (Err(e), _) | (_, Err(e)) => err_str(e),
        }
    }))
}

unsafe fn join_consent(
    replace_circle: bool,
    circle: *const c_char,
) -> Result<unisync_core::JoinConsent, String> {
    let circle = if circle.is_null() {
        None
    } else {
        Some(required_c_str(circle, "circle")?)
    };
    Ok(unisync_core::JoinConsent {
        replace_circle,
        circle,
    })
}

/// Initiates a nearby LAN pairing request with `device_id`.
///
/// # Safety
/// `device_id` must be a valid NUL-terminated UTF-8 hex device ID string.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_request_nearby_pairing(
    device_id: *const c_char,
) -> *mut c_char {
    into_c_string(ffi_guard(|| match required_c_str(device_id, "device_id") {
        Ok(id) => core_bridge::request_nearby_pairing(id),
        Err(e) => err_str(e),
    }))
}

/// Approves or declines the pending pairing prompt, on either device and for every pairing route.
///
/// # Safety
/// `request_id` must be a valid NUL-terminated UTF-8 UUID string.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_respond_to_nearby_pairing(
    request_id: *const c_char,
    approve: bool,
) -> *mut c_char {
    into_c_string(ffi_guard(|| {
        match required_c_str(request_id, "request_id") {
            Ok(id) => core_bridge::respond_to_nearby_pairing(id, approve),
            Err(e) => err_str(e),
        }
    }))
}

/// Revokes a device from the Circle and rotates the Circle epoch key.
///
/// # Safety
/// `device_id` must be a valid NUL-terminated UTF-8 hex ID; `reason` may be null.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_revoke_device(
    device_id: *const c_char,
    reason: *const c_char,
) -> *mut c_char {
    into_c_string(ffi_guard(|| {
        let id = match required_c_str(device_id, "device_id") {
            Ok(v) => v,
            Err(e) => return err_str(e),
        };
        let why = match optional_c_str(reason, "reason") {
            Ok(Some(v)) if !v.trim().is_empty() => v,
            Ok(_) => "revoked from iOS".into(),
            Err(e) => return err_str(e),
        };
        core_bridge::revoke_device(id, why)
    }))
}

/// Configures (or clears when null/empty) the optional Tier 4 offline relay URL & token.
///
/// # Safety
/// `url` and `token` must be null or valid NUL-terminated UTF-8 strings.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_configure_relay(
    url: *const c_char,
    token: *const c_char,
) -> *mut c_char {
    into_c_string(ffi_guard(|| {
        let u = match optional_c_str(url, "url") {
            Ok(v) => v,
            Err(e) => return err_str(e),
        };
        let t = match optional_c_str(token, "token") {
            Ok(v) => v,
            Err(e) => return err_str(e),
        };
        core_bridge::configure_relay(u, t)
    }))
}

/// Initiates an unlimited-size direct file/folder transfer to `peer_id`.
///
/// # Safety
/// `peer_id` and `paths_json` must be valid NUL-terminated UTF-8 strings; `note` may be null.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_send_files(
    peer_id: *const c_char,
    paths_json: *const c_char,
    note: *const c_char,
) -> *mut c_char {
    into_c_string(ffi_guard(|| {
        let peer = match required_c_str(peer_id, "peer_id") {
            Ok(v) => v,
            Err(e) => return err_str(e),
        };
        let paths = match required_c_str(paths_json, "paths_json") {
            Ok(v) => v,
            Err(e) => return err_str(e),
        };
        let note_opt = match optional_c_str(note, "note") {
            Ok(v) => v,
            Err(e) => return err_str(e),
        };
        core_bridge::send_files(peer, paths, note_opt)
    }))
}

#[no_mangle]
pub extern "C" fn unisync_ffi_list_transfers() -> *mut c_char {
    into_c_string(ffi_guard(core_bridge::list_transfers))
}

/// Accepts an incoming direct file transfer.
///
/// # Safety
/// `transfer_id` must be a valid NUL-terminated UTF-8 UUID string; `save_dir` may be null.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_accept_transfer(
    transfer_id: *const c_char,
    save_dir: *const c_char,
) -> *mut c_char {
    into_c_string(ffi_guard(|| {
        let id = match required_c_str(transfer_id, "transfer_id") {
            Ok(v) => v,
            Err(e) => return err_str(e),
        };
        let dir = match optional_c_str(save_dir, "save_dir") {
            Ok(v) => v,
            Err(e) => return err_str(e),
        };
        core_bridge::accept_transfer(id, dir)
    }))
}

/// Declines an incoming direct file transfer.
///
/// # Safety
/// `transfer_id` must be a valid NUL-terminated UTF-8 UUID string; `reason` may be null.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_decline_transfer(
    transfer_id: *const c_char,
    reason: *const c_char,
) -> *mut c_char {
    into_c_string(ffi_guard(|| {
        let id = match required_c_str(transfer_id, "transfer_id") {
            Ok(v) => v,
            Err(e) => return err_str(e),
        };
        let why = match optional_c_str(reason, "reason") {
            Ok(v) => v,
            Err(e) => return err_str(e),
        };
        core_bridge::decline_transfer(id, why)
    }))
}

/// Cancels an active direct file transfer.
///
/// # Safety
/// `transfer_id` must be a valid NUL-terminated UTF-8 UUID string; `reason` may be null.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_cancel_transfer(
    transfer_id: *const c_char,
    reason: *const c_char,
) -> *mut c_char {
    into_c_string(ffi_guard(|| {
        let id = match required_c_str(transfer_id, "transfer_id") {
            Ok(v) => v,
            Err(e) => return err_str(e),
        };
        let why = match optional_c_str(reason, "reason") {
            Ok(v) => v,
            Err(e) => return err_str(e),
        };
        core_bridge::cancel_transfer(id, why)
    }))
}

/// Configures auto-accept and default download directory for direct file transfers.
///
/// # Safety
/// `download_dir` must be null or a valid NUL-terminated UTF-8 path string.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_configure_transfers(
    auto_accept: bool,
    download_dir: *const c_char,
) -> *mut c_char {
    into_c_string(ffi_guard(|| {
        let dir = match optional_c_str(download_dir, "download_dir") {
            Ok(v) => v,
            Err(e) => return err_str(e),
        };
        core_bridge::configure_transfers(auto_accept, dir)
    }))
}

/// Checks the Sparkle 2.0 Appcast for a newer verified release for the current target.
///
/// # Safety
/// `feed_url` must be null or a valid NUL-terminated UTF-8 URL string.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_check_for_updates(feed_url: *const c_char) -> *mut c_char {
    into_c_string(ffi_guard(|| match optional_c_str(feed_url, "feed_url") {
        Ok(url) => core_bridge::check_for_updates_current(url),
        Err(e) => err_str(e),
    }))
}

/// # Safety
/// `input_json` must be a valid NUL-terminated UTF-8 JSON string matching `OtpCaptureInput`.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_capture_otp(input_json: *const c_char) -> *mut c_char {
    into_c_string(ffi_guard(|| {
        match required_c_str(input_json, "input_json") {
            Ok(v) => core_bridge::capture_otp(v),
            Err(e) => err_str(e),
        }
    }))
}

/// # Safety
/// `item_id` must be a valid NUL-terminated UTF-8 UUID string.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_consume_otp(
    item_id: *const c_char,
    burn: bool,
) -> *mut c_char {
    into_c_string(ffi_guard(|| match required_c_str(item_id, "item_id") {
        Ok(v) => core_bridge::consume_otp(v, burn),
        Err(e) => err_str(e),
    }))
}

/// # Safety
/// `item_id` must be a valid NUL-terminated UTF-8 UUID string.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_dismiss_otp(
    item_id: *const c_char,
    suppress_sender: bool,
) -> *mut c_char {
    into_c_string(ffi_guard(|| match required_c_str(item_id, "item_id") {
        Ok(v) => core_bridge::dismiss_otp(v, suppress_sender),
        Err(e) => err_str(e),
    }))
}

#[no_mangle]
pub extern "C" fn unisync_ffi_list_active_otps() -> *mut c_char {
    into_c_string(ffi_guard(core_bridge::list_active_otps))
}

#[no_mangle]
pub extern "C" fn unisync_ffi_get_otp_config() -> *mut c_char {
    into_c_string(ffi_guard(core_bridge::get_otp_config))
}

/// # Safety
/// `config_json` must be a valid NUL-terminated UTF-8 JSON string matching `OtpConfig`.
#[no_mangle]
pub unsafe extern "C" fn unisync_ffi_set_otp_config(config_json: *const c_char) -> *mut c_char {
    into_c_string(ffi_guard(|| {
        match required_c_str(config_json, "config_json") {
            Ok(v) => core_bridge::set_otp_config(v),
            Err(e) => err_str(e),
        }
    }))
}

#[no_mangle]
pub extern "C" fn unisync_ffi_smart_lens_counts() -> *mut c_char {
    into_c_string(ffi_guard(core_bridge::smart_lens_counts))
}

// -----------------------------------------------------------------------------
// Android JNI Exports (`org.unisync.android.nativebridge.UniSyncBridge`)
// -----------------------------------------------------------------------------

#[cfg(target_os = "android")]
mod android_jni {
    use uuid::Uuid;
    use super::{
        core_bridge, err_str, ffi_guard, ffi_void_guard, lock_slot, ok_str, register_secret_vault,
        VaultCipher, WrappedFileSecretVault,
    };
    use jni::objects::{GlobalRef, JByteArray, JClass, JObject, JString, JValue};
    use jni::sys::{jboolean, jbyteArray, jint, jlong, jstring};
    use jni::{JNIEnv, JavaVM};
    use std::path::PathBuf;
    use std::sync::Arc;
    use unisync_core::CryptoError;
    use unisync_protocol::PlatformKind;

    struct AndroidKeystoreCipher {
        vm: Arc<JavaVM>,
        vault: Arc<GlobalRef>,
    }

    impl AndroidKeystoreCipher {
        fn invoke_bytes(&self, method: &str, input: &[u8]) -> Result<Vec<u8>, CryptoError> {
            let mut env = self
                .vm
                .attach_current_thread()
                .map_err(|e| CryptoError::Vault(format!("JNI attach failed: {e}")))?;
            let j_in = env.byte_array_from_slice(input).map_err(|e| {
                CryptoError::Vault(format!("JNI byte array allocation failed: {e}"))
            })?;
            // Kotlin `object AndroidKeystoreVault` compiles `@JvmStatic` methods as
            // `public static final` only (no instance method). Prefer static dispatch on the
            // vault's class when available and fall back to instance dispatch for custom objects.
            let cls = env.get_object_class(self.vault.as_obj()).map_err(|e| {
                clear_jni_exception(&mut env);
                CryptoError::Vault(format!("AndroidKeystoreVault class lookup failed: {e}"))
            })?;
            let call = if env.get_static_method_id(&cls, method, "([B)[B").is_ok() {
                env.call_static_method(&cls, method, "([B)[B", &[JValue::Object(&j_in)])
            } else {
                clear_jni_exception(&mut env);
                env.call_method(
                    self.vault.as_obj(),
                    method,
                    "([B)[B",
                    &[JValue::Object(&j_in)],
                )
            };
            let out_val = match call {
                Ok(v) => v,
                Err(e) => {
                    clear_jni_exception(&mut env);
                    return Err(CryptoError::Vault(format!(
                        "AndroidKeystoreVault.{method} failed: {e}"
                    )));
                }
            };
            let out_obj = match out_val.l() {
                Ok(o) => o,
                Err(e) => {
                    clear_jni_exception(&mut env);
                    return Err(CryptoError::Vault(format!(
                        "AndroidKeystoreVault.{method} invalid return: {e}"
                    )));
                }
            };
            if out_obj.is_null() {
                clear_jni_exception(&mut env);
                return Err(CryptoError::Vault(format!(
                    "AndroidKeystoreVault.{method} returned null"
                )));
            }
            let out_arr = JByteArray::from(out_obj);
            let bytes = match env.convert_byte_array(out_arr) {
                Ok(b) => b,
                Err(e) => {
                    clear_jni_exception(&mut env);
                    return Err(CryptoError::Vault(format!(
                        "AndroidKeystoreVault.{method} byte conversion failed: {e}"
                    )));
                }
            };
            clear_jni_exception(&mut env);
            Ok(bytes)
        }
    }

    impl VaultCipher for AndroidKeystoreCipher {
        fn protect(&self, plaintext: &[u8]) -> Result<Vec<u8>, CryptoError> {
            self.invoke_bytes("protect", plaintext)
        }

        fn unprotect(&self, ciphertext: &[u8]) -> Result<Vec<u8>, CryptoError> {
            self.invoke_bytes("unprotect", ciphertext)
        }
    }

    fn clear_jni_exception(env: &mut JNIEnv) {
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
    }

    fn get_str(env: &mut JNIEnv, s: JString) -> String {
        if s.is_null() {
            return String::new();
        }
        match env.get_string(&s) {
            Ok(j) => j.into(),
            Err(_) => {
                clear_jni_exception(env);
                String::new()
            }
        }
    }

    fn get_opt_str(env: &mut JNIEnv, s: JString) -> Option<String> {
        if s.is_null() {
            return None;
        }
        let v = get_str(env, s);
        if v.is_empty() {
            None
        } else {
            Some(v)
        }
    }

    fn ret_str(env: &mut JNIEnv, s: String) -> jstring {
        clear_jni_exception(env);
        env.new_string(s)
            .or_else(|_| {
                clear_jni_exception(env);
                env.new_string(r#"{"ok":false,"error":"jni string allocation failed"}"#)
            })
            .map(|j| j.into_raw())
            .unwrap_or(std::ptr::null_mut())
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeRegisterKeystoreVault(
        mut env: JNIEnv,
        _class: JClass,
        data_dir: JString,
        vault_obj: JObject,
    ) -> jstring {
        let resp = ffi_guard(|| {
            if vault_obj.is_null() {
                register_secret_vault(None);
                return ok_str(serde_json::json!({ "registered": false }));
            }
            let dir = get_str(&mut env, data_dir);
            if dir.trim().is_empty() {
                return err_str("data_dir must not be empty");
            }
            let (Ok(vm), Ok(gref)) = (env.get_java_vm(), env.new_global_ref(vault_obj)) else {
                clear_jni_exception(&mut env);
                return err_str("failed capturing AndroidKeystoreVault JNI reference");
            };
            let cipher: Arc<dyn VaultCipher> = Arc::new(AndroidKeystoreCipher {
                vm: Arc::new(vm),
                vault: Arc::new(gref),
            });
            let root = PathBuf::from(dir);
            let wrapped = WrappedFileSecretVault::new(
                root.join("identity.vault.sealed"),
                root.join("identity.vault"),
                cipher,
            );
            register_secret_vault(Some(Arc::new(wrapped)));
            ok_str(serde_json::json!({ "registered": true }))
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeRestoreMigration(
        mut env: JNIEnv,
        _class: JClass,
        fd: jint,
        data_dir: JString,
        passphrase: JString,
    ) -> jstring {
        let resp = ffi_guard(|| {
            use std::os::fd::FromRawFd;
            if fd < 0 {
                return err_str("Cannot read the migration archive");
            }
            // Android's ParcelFileDescriptor gives ownership to Rust via detachFd().
            let archive = unsafe { std::fs::File::from_raw_fd(fd) };
            let path = std::path::PathBuf::from(get_str(&mut env, data_dir));
            let passphrase = zeroize::Zeroizing::new(get_str(&mut env, passphrase));
            let engine = lock_slot();
            if engine.is_some() {
                return err_str("Restore requires a fresh UniSync installation");
            }
            match unisync_core::android_migration::restore_android_profile(
                archive,
                &passphrase,
                &path,
            ) {
                Ok(_) => ok_str(serde_json::json!({})),
                Err(error) => err_str(error.to_string()),
            }
        });
        ret_str(&mut env, resp)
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
        let resp = ffi_guard(|| {
            android_logger::init_once(
                android_logger::Config::default()
                    .with_max_level(tracing::log::LevelFilter::Info)
                    .with_tag("UniSyncRust"),
            );
            let Ok(port_u16) = u16::try_from(port) else {
                return err_str("invalid UDP/QUIC port");
            };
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
                            clear_jni_exception(&mut e);
                        }
                    });

                    let vm2 = vm.clone();
                    let g2 = gref.clone();
                    let on_change: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
                        if let Ok(mut e) = vm2.attach_current_thread() {
                            let _ = e.call_method(g2.as_obj(), "onStateChanged", "()V", &[]);
                            clear_jni_exception(&mut e);
                        }
                    });
                    (Some(on_remote), Some(on_change))
                } else {
                    clear_jni_exception(&mut env);
                    (None, None)
                }
            } else {
                (None, None)
            };

            core_bridge::start_engine(
                dir,
                name,
                PlatformKind::Android,
                port_u16,
                on_remote,
                on_change,
            )
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeStop(
        mut env: JNIEnv,
        _class: JClass,
    ) -> jstring {
        let resp = ffi_guard(core_bridge::stop_engine);
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeGetStatus(
        mut env: JNIEnv,
        _class: JClass,
    ) -> jstring {
        let resp = ffi_guard(core_bridge::get_status);
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeGetClipboardDownloadPolicy(
        mut env: JNIEnv,
        _class: JClass,
    ) -> jstring {
        let resp = ffi_guard(core_bridge::get_clipboard_download_policy);
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeSetClipboardDownloadPolicy(
        mut env: JNIEnv,
        _class: JClass,
        mode: JString,
        limit_bytes: jlong,
        apply_to_circle: jboolean,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let mode = get_str(&mut env, mode);
            match u64::try_from(limit_bytes) {
                Ok(limit) => {
                    core_bridge::set_clipboard_download_policy(mode, limit, apply_to_circle != 0)
                }
                Err(_) => err_str("invalid clipboard download limit"),
            }
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeKeepClipboardItemOffline(
        mut env: JNIEnv,
        _class: JClass,
        id: JString,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let id = get_str(&mut env, id);
            core_bridge::keep_clipboard_item_offline(id)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeClipboardDeliveryStatus(
        mut env: JNIEnv,
        _class: JClass,
        item_id: JString,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let id = get_str(&mut env, item_id);
            core_bridge::clipboard_delivery_status(id)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeItemText(
        mut env: JNIEnv,
        _class: JClass,
        item_id: JString,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let id = get_str(&mut env, item_id);
            core_bridge::item_text(&id)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeRefreshConnectivity(
        mut env: JNIEnv,
        _class: JClass,
    ) -> jstring {
        let resp = ffi_guard(core_bridge::refresh_connectivity);
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeWorkspace(
        mut env: JNIEnv,
        _class: JClass,
        operation: JString,
        args: JString,
    ) -> jstring {
        let resp = ffi_guard(|| {
            core_bridge::workspace_request(get_str(&mut env, operation), get_str(&mut env, args))
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeSearchItems(
        mut env: JNIEnv,
        _class: JClass,
        query: JString,
        pinned_only: jboolean,
        limit: jint,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let q = get_opt_str(&mut env, query);
            core_bridge::search_items(q, pinned_only != 0, limit.max(1) as u32)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeCaptureText(
        mut env: JNIEnv,
        _class: JClass,
        text: JString,
        html: JString,
        source_app: JString,
        is_sensitive: jboolean,
        team_only: jboolean,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let t = get_str(&mut env, text);
            let h = get_opt_str(&mut env, html);
            let src = get_opt_str(&mut env, source_app);
            core_bridge::capture_text_representations(t, h, None, src, is_sensitive != 0, Vec::new(), team_only != 0)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeReadCachedImageComponent(
        mut env: JNIEnv,
        _class: JClass,
        item_id: JString,
        index: jint,
        max_bytes: jlong,
    ) -> jbyteArray {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let id = get_str(&mut env, item_id);
            let bytes = core_bridge::cached_image_component(&id, index, max_bytes)?;
            env.byte_array_from_slice(&bytes).ok().map(|array| array.into_raw())
        })).ok().flatten().unwrap_or(std::ptr::null_mut())
    }

    // The import runs on a native worker. Hold the LongSupplier only until the
    // post-I/O check, and fail closed if the JVM can no longer run that check.
    fn screenshot_guard(env: &mut JNIEnv, guard: JObject) -> Option<impl FnOnce() -> i64 + Send + 'static> {
        let vm = env.get_java_vm().ok()?;
        let guard = env.new_global_ref(guard).ok()?;
        Some(move || {
            let Ok(mut env) = vm.attach_current_thread() else { return -1 };
            match env.call_method(guard.as_obj(), "getAsLong", "()J", &[]).and_then(|v| v.j()) {
                Ok(ms) => ms,
                Err(_) => {
                    clear_jni_exception(&mut env);
                    -1
                }
            }
        })
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeCaptureScreenshotFile(
        mut env: JNIEnv,
        _class: JClass,
        path: JString,
        mime_type: JString,
        share: jboolean,
        thumbnail: JByteArray,
        previous: JString,
        guard: JObject,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let Some(history_at_ms) = screenshot_guard(&mut env, guard) else {
                clear_jni_exception(&mut env);
                return err_str("Could not check screenshot capture state");
            };
            let preview = if !thumbnail.is_null()
                && env.get_array_length(&thumbnail).is_ok_and(|len| (1..=65536).contains(&len))
            {
                env.convert_byte_array(&thumbnail).ok()
            } else {
                None
            };
            // The sampled preview is optional. A failed JNI allocation must
            // not prevent reading the path or saving the full original.
            if preview.is_none() && !thumbnail.is_null() {
                clear_jni_exception(&mut env);
            }
            core_bridge::capture_screenshot_file(
                get_str(&mut env, path),
                get_str(&mut env, mime_type),
                share != 0,
                preview,
                get_opt_str(&mut env, previous).and_then(|s| Uuid::parse_str(&s).ok()),
                history_at_ms,
            )
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeCaptureScreenshot(
        mut env: JNIEnv,
        _class: JClass,
        bytes: JByteArray,
        mime_type: JString,
        share: jboolean,
        previous: JString,
        guard: JObject,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let Some(history_at_ms) = screenshot_guard(&mut env, guard) else {
                clear_jni_exception(&mut env);
                return err_str("Could not check screenshot capture state");
            };
            if bytes.is_null() || !env.get_array_length(&bytes).is_ok_and(|len| {
                (1..=super::MAX_ANDROID_IMAGE_BYTES).contains(&(len as usize))
            }) {
                clear_jni_exception(&mut env);
                return err_str("Invalid screenshot size");
            }
            let Ok(raw) = env.convert_byte_array(bytes) else {
                clear_jni_exception(&mut env);
                return err_str("Could not read screenshot");
            };
            core_bridge::capture_screenshot(
                raw, get_str(&mut env, mime_type), share != 0,
                get_opt_str(&mut env, previous).and_then(|s| Uuid::parse_str(&s).ok()), history_at_ms,
            )
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeCaptureImage(
        mut env: JNIEnv,
        _class: JClass,
        bytes: JByteArray,
        mime_type: JString,
        source_app: JString,
    ) -> jstring {
        let resp = ffi_guard(|| {
            if bytes.is_null() {
                return err_str("image bytes must not be null");
            }
            let array_len = match env.get_array_length(&bytes) {
                Ok(len) => len,
                Err(_) => {
                    clear_jni_exception(&mut env);
                    return err_str("failed to inspect image byte array length");
                }
            };
            if array_len <= 0 || (array_len as usize) > super::MAX_FFI_IMAGE_BYTES {
                return err_str("Invalid image bytes.");
            }
            let raw = match env.convert_byte_array(bytes) {
                Ok(v) => v,
                Err(_) => {
                    clear_jni_exception(&mut env);
                    return err_str("failed to read image byte array");
                }
            };
            let mime = get_str(&mut env, mime_type);
            let src = get_opt_str(&mut env, source_app);
            core_bridge::capture_image(raw, mime, src)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeCaptureImageFile(
        mut env: JNIEnv,
        _class: JClass,
        path: JString,
        mime_type: JString,
        source_app: JString,
        team_only: jboolean,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let p = get_str(&mut env, path);
            let mime = get_str(&mut env, mime_type);
            let src = get_opt_str(&mut env, source_app);
            core_bridge::capture_image_file(p, mime, src, team_only != 0)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeCaptureFiles(
        mut env: JNIEnv,
        _class: JClass,
        paths_json: JString,
        source_app: JString,
        team_only: jboolean,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let paths_json = get_str(&mut env, paths_json);
            let src = get_opt_str(&mut env, source_app);
            let paths = match serde_json::from_str(&paths_json) {
                Ok(paths) => paths,
                Err(e) => return err_str(e.to_string()),
            };
            core_bridge::capture_files_with_formats(paths, src, true, Vec::new(), team_only != 0)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeCleanupClipboardImports(
        mut env: JNIEnv,
        _class: JClass,
    ) -> jstring {
        let resp = ffi_guard(core_bridge::cleanup_android_clipboard_imports);
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativePullBlob(
        mut env: JNIEnv,
        _class: JClass,
        item_id: JString,
        out_path: JString,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let id = get_str(&mut env, item_id);
            let out = get_str(&mut env, out_path);
            core_bridge::pull_blob(id, out, true)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeSendFiles(
        mut env: JNIEnv,
        _class: JClass,
        peer_id: JString,
        paths_json: JString,
        note: JString,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let pid = get_str(&mut env, peer_id);
            let pj = get_str(&mut env, paths_json);
            let n = get_opt_str(&mut env, note);
            core_bridge::send_files(pid, pj, n)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeListTransfers(
        mut env: JNIEnv,
        _class: JClass,
    ) -> jstring {
        let resp = ffi_guard(core_bridge::list_transfers);
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeAcceptTransfer(
        mut env: JNIEnv,
        _class: JClass,
        transfer_id: JString,
        save_dir: JString,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let id = get_str(&mut env, transfer_id);
            let dir = get_opt_str(&mut env, save_dir);
            core_bridge::accept_transfer(id, dir)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeDeclineTransfer(
        mut env: JNIEnv,
        _class: JClass,
        transfer_id: JString,
        reason: JString,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let id = get_str(&mut env, transfer_id);
            let r = get_opt_str(&mut env, reason);
            core_bridge::decline_transfer(id, r)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeCancelTransfer(
        mut env: JNIEnv,
        _class: JClass,
        transfer_id: JString,
        reason: JString,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let id = get_str(&mut env, transfer_id);
            let r = get_opt_str(&mut env, reason);
            core_bridge::cancel_transfer(id, r)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeConfigureTransfers(
        mut env: JNIEnv,
        _class: JClass,
        auto_accept: jboolean,
        download_dir: JString,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let dir = get_opt_str(&mut env, download_dir);
            core_bridge::configure_transfers(auto_accept != 0, dir)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeCheckForUpdates(
        mut env: JNIEnv,
        _class: JClass,
        feed_url: JString,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let url = get_opt_str(&mut env, feed_url);
            core_bridge::check_for_updates_current(url)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeDownloadVerifiedUpdate(
        mut env: JNIEnv,
        _class: JClass,
        feed_url: JString,
        dest_dir: JString,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let url = get_opt_str(&mut env, feed_url);
            let dir = get_str(&mut env, dest_dir);
            core_bridge::download_verified_update_current(url, dir)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeStartPairing(
        mut env: JNIEnv,
        _class: JClass,
        qr_mode: jboolean,
    ) -> jstring {
        let resp = ffi_guard(|| core_bridge::start_pairing(qr_mode != 0));
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeCancelPinPairing(
        _env: JNIEnv,
        _class: JClass,
    ) {
        ffi_void_guard(core_bridge::cancel_pin_pairing);
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativePairWithPin(
        mut env: JNIEnv,
        _class: JClass,
        addr: JString,
        pin: JString,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let a = get_str(&mut env, addr);
            let p = get_str(&mut env, pin);
            core_bridge::pair_with_pin(a, p)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativePairWithPinAuto(
        mut env: JNIEnv,
        _class: JClass,
        target: JString,
        pin: JString,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let t = get_str(&mut env, target);
            let p = get_str(&mut env, pin);
            core_bridge::pair_with_pin_auto(t, p)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativePairWithQr(
        mut env: JNIEnv,
        _class: JClass,
        uri: JString,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let u = get_str(&mut env, uri);
            core_bridge::pair_with_qr(u)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativePairingJoinDetails(
        mut env: JNIEnv,
        _class: JClass,
        uri: JString,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let u = get_str(&mut env, uri);
            core_bridge::pairing_join_details(u)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeJoinWithPin(
        mut env: JNIEnv,
        _class: JClass,
        target: JString,
        pin: JString,
        replace_circle: jboolean,
        circle: JString,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let t = get_str(&mut env, target);
            let p = get_str(&mut env, pin);
            let consent = unisync_core::JoinConsent {
                replace_circle: replace_circle != 0,
                circle: Some(get_str(&mut env, circle)),
            };
            core_bridge::join_with_pin(t, p, consent)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeJoinWithQr(
        mut env: JNIEnv,
        _class: JClass,
        uri: JString,
        replace_circle: jboolean,
        circle: JString,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let u = get_str(&mut env, uri);
            let consent = unisync_core::JoinConsent {
                replace_circle: replace_circle != 0,
                circle: Some(get_str(&mut env, circle)),
            };
            core_bridge::join_with_qr(u, consent)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeRequestNearbyPairing(
        mut env: JNIEnv,
        _class: JClass,
        device_id: JString,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let id = get_str(&mut env, device_id);
            core_bridge::request_nearby_pairing(id)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeRespondToNearbyPairing(
        mut env: JNIEnv,
        _class: JClass,
        request_id: JString,
        approve: jboolean,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let id = get_str(&mut env, request_id);
            core_bridge::respond_to_nearby_pairing(id, approve != 0)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeDeleteItem(
        mut env: JNIEnv,
        _class: JClass,
        item_id: JString,
        local_only: jboolean,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let id = get_str(&mut env, item_id);
            core_bridge::delete_item(id, local_only != 0)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeRestoreItem(
        mut env: JNIEnv,
        _class: JClass,
        item_id: JString,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let id = get_str(&mut env, item_id);
            core_bridge::restore_item(id)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativePromoteItem(
        mut env: JNIEnv,
        _class: JClass,
        item_id: JString,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let id = get_str(&mut env, item_id);
            core_bridge::promote_item(id)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeEditText(
        mut env: JNIEnv,
        _class: JClass,
        item_id: JString,
        new_text: JString,
        new_html: JString,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let id = get_str(&mut env, item_id);
            let text = get_str(&mut env, new_text);
            let html = get_opt_str(&mut env, new_html);
            core_bridge::edit_text(id, text, html)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeSetTags(
        mut env: JNIEnv,
        _class: JClass,
        item_id: JString,
        tags_json: JString,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let id = get_str(&mut env, item_id);
            let tags = get_str(&mut env, tags_json);
            core_bridge::set_tags(id, tags)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeSetOcrText(
        mut env: JNIEnv,
        _class: JClass,
        item_id: JString,
        ocr_text: JString,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let id = get_str(&mut env, item_id);
            let text = get_str(&mut env, ocr_text);
            core_bridge::set_ocr_text(id, text)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeSetDeviceName(
        mut env: JNIEnv,
        _class: JClass,
        device_name: JString,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let name = get_str(&mut env, device_name);
            core_bridge::set_device_name(name)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeSetPinned(
        mut env: JNIEnv,
        _class: JClass,
        item_id: JString,
        pinned: jboolean,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let id = get_str(&mut env, item_id);
            core_bridge::set_pinned(id, pinned != 0)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeRevokeDevice(
        mut env: JNIEnv,
        _class: JClass,
        device_id: JString,
        reason: JString,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let id = get_str(&mut env, device_id);
            let r = get_str(&mut env, reason);
            core_bridge::revoke_device(id, r)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeConfigureRelay(
        mut env: JNIEnv,
        _class: JClass,
        url: JString,
        token: JString,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let u = get_opt_str(&mut env, url);
            let t = get_opt_str(&mut env, token);
            core_bridge::configure_relay(u, t)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeCaptureOtp(
        mut env: JNIEnv,
        _class: JClass,
        input_json: JString,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let json = get_str(&mut env, input_json);
            core_bridge::capture_otp(json)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeConsumeOtp(
        mut env: JNIEnv,
        _class: JClass,
        item_id: JString,
        burn: jboolean,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let id = get_str(&mut env, item_id);
            core_bridge::consume_otp(id, burn != 0)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeDismissOtp(
        mut env: JNIEnv,
        _class: JClass,
        item_id: JString,
        suppress_sender: jboolean,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let id = get_str(&mut env, item_id);
            core_bridge::dismiss_otp(id, suppress_sender != 0)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeListActiveOtps(
        mut env: JNIEnv,
        _class: JClass,
    ) -> jstring {
        let resp = ffi_guard(core_bridge::list_active_otps);
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeGetOtpConfig(
        mut env: JNIEnv,
        _class: JClass,
    ) -> jstring {
        let resp = ffi_guard(core_bridge::get_otp_config);
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeSetOtpConfig(
        mut env: JNIEnv,
        _class: JClass,
        config_json: JString,
    ) -> jstring {
        let resp = ffi_guard(|| {
            let json = get_str(&mut env, config_json);
            core_bridge::set_otp_config(json)
        });
        ret_str(&mut env, resp)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_unisync_android_nativebridge_UniSyncBridge_nativeSmartLensCounts(
        mut env: JNIEnv,
        _class: JClass,
    ) -> jstring {
        let resp = ffi_guard(core_bridge::smart_lens_counts);
        ret_str(&mut env, resp)
    }
}

#[cfg(test)]
mod clipboard_tests {
    use super::*;
    use std::time::{Duration, Instant};

    type IosEventSender = std::sync::mpsc::Sender<(u8, Option<Uuid>)>;
    static FIXTURE_LOCK: Mutex<()> = Mutex::new(());
    static IOS_EVENTS: Mutex<Option<IosEventSender>> = Mutex::new(None);

    #[test]
    fn stopped_engine_file_send_is_retryable_without_an_attempt_id() {
        let _guard = FIXTURE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        assert!(lock_slot().is_none());
        let response = core_bridge::send_files(DeviceId([7; 16]).to_hex(), "[]".into(), None);
        let result: serde_json::Value = serde_json::from_str(&response).unwrap();
        assert_eq!(result["ok"], false);
        assert_eq!(result["error"], "engine not started");
        assert!(result.get("unconfirmed").is_none());
        assert!(result.get("attempt_id").is_none());
    }

    #[test]
    fn queued_mobile_copy_keeps_its_original_clock_and_skips_edited_content() {
        let dir = tempfile::tempdir().unwrap();
        let mut config =
            EngineConfig::default_for(dir.path().into(), "Mobile".into(), PlatformKind::Android);
        config.bind_addr = SocketAddr::from(([127, 0, 0, 1], 0));
        config.enable_mdns = false;
        config.enable_iroh = false;
        config.url_previews_enabled = false;
        let runtime = Runtime::new().unwrap();
        let engine = runtime.block_on(UniSyncEngine::start(config)).unwrap();
        let clip = runtime
            .block_on(engine.capture_local_text(
                "Synthetic copy".into(),
                None,
                None,
                &ClipboardProbe::default(),
            ))
            .unwrap()
            .unwrap();
        let (output, received) = std::sync::mpsc::channel();
        let callbacks = EventCallbacks {
            on_remote_paste: Some(Arc::new(move |json| {
                output.send(json).unwrap();
            })),
            ..Default::default()
        };
        let (tx, rx) = tokio::sync::mpsc::channel(2);
        let thread = spawn_callback_thread(
            Arc::downgrade(&engine),
            Arc::new(Mutex::new(callbacks)),
            Arc::new(AtomicBool::new(false)),
            rx,
        )
        .unwrap();
        let copy = || CallbackDispatch::RemotePaste(clip.id, clip.updated_hlc, clip.content_hash);
        assert!(runtime.block_on(engine.set_pinned(clip.id, true)).unwrap());
        tx.blocking_send(copy()).unwrap();
        let json = received.recv_timeout(Duration::from_secs(5)).unwrap();
        let item: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(item["is_pinned"], true);
        assert_eq!(item["updated_ms"], clip.updated_hlc.physical_ms);
        assert_eq!(item["updated_logical"], clip.updated_hlc.logical);
        assert_eq!(item["copied_ms"], clip.last_copied_hlc().physical_ms);
        assert_eq!(item["copied_logical"], clip.last_copied_hlc().logical);
        assert_eq!(item["copied_device_id"], clip.last_copied_hlc().node_id.to_hex());
        assert!(runtime.block_on(engine.promote_item(clip.id)).unwrap().is_some());
        tx.blocking_send(copy()).unwrap();
        assert!(runtime.block_on(engine.edit_text(clip.id, "Edited".into(), None)).unwrap());
        tx.blocking_send(copy()).unwrap();
        drop(tx);
        thread.join().unwrap();
        assert!(received.try_recv().is_err(), "an edit became a new clipboard write");
        engine.shutdown();
    }

    #[test]
    fn queued_clip_is_filtered_when_the_active_space_changes() {
        let dir = tempfile::tempdir().unwrap();
        let mut config =
            EngineConfig::default_for(dir.path().into(), "Fixture".into(), PlatformKind::Ios);
        config.bind_addr = SocketAddr::from(([127, 0, 0, 1], 0));
        config.enable_mdns = false;
        config.enable_iroh = false;
        config.url_previews_enabled = false;
        let runtime = Runtime::new().unwrap();
        let engine = runtime.block_on(UniSyncEngine::start(config)).unwrap();
        engine.set_spaces_enabled(true).unwrap();
        let clip = runtime
            .block_on(engine.capture_local_text(
                "Synthetic Personal clip".into(),
                None,
                None,
                &ClipboardProbe::default(),
            ))
            .unwrap()
            .unwrap();
        assert!(workspace::require_visible(&engine, clip.id).is_ok());

        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (resume_tx, resume_rx) = std::sync::mpsc::channel::<()>();
        let (clip_tx, clip_rx) = std::sync::mpsc::channel();
        let resume_rx = Mutex::new(resume_rx);
        let callbacks = EventCallbacks {
            on_state_change: Some(Arc::new(move || {
                let _ = entered_tx.send(());
                let _ = resume_rx.lock().unwrap().recv();
            })),
            on_remote_paste: Some(Arc::new(move |clip| {
                let _ = clip_tx.send(clip);
            })),
            ..Default::default()
        };
        let (tx, rx) = tokio::sync::mpsc::channel(2);
        let thread = spawn_callback_thread(
            Arc::downgrade(&engine),
            Arc::new(Mutex::new(callbacks)),
            Arc::new(AtomicBool::new(false)),
            rx,
        )
        .unwrap();
        tx.blocking_send(CallbackDispatch::Changed(IOS_EVENT_CHANGED))
            .unwrap();
        entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        tx.blocking_send(CallbackDispatch::RemotePaste(clip.id, clip.updated_hlc, clip.content_hash))
            .unwrap();
        engine
            .set_active_space_scope(unisync_core::SpaceScope::Work)
            .unwrap();
        assert!(workspace::require_visible(&engine, clip.id).is_err());
        drop(tx);
        // Release every possible change callback so the thread can always finish on a regression.
        drop(resume_tx);
        thread.join().unwrap();
        assert!(
            clip_rx.try_recv().is_err(),
            "queued Personal clip escaped into Work"
        );
        assert!(
            entered_rx.try_recv().is_err(),
            "hidden clip emitted a change callback"
        );
        engine.shutdown();
    }

    #[test]
    fn callback_worker_stop_waits_for_the_active_call_and_discards_queued_calls() {
        let runtime = Runtime::new().unwrap();
        let (calls_tx, calls_rx) = std::sync::mpsc::channel();
        let (resume_tx, resume_rx) = std::sync::mpsc::channel::<()>();
        let resume_rx = Mutex::new(resume_rx);
        let callbacks = EventCallbacks {
            on_state_change: Some(Arc::new(move || {
                let _ = calls_tx.send(());
                let _ = resume_rx.lock().unwrap().recv();
            })),
            ..Default::default()
        };
        let (tx, rx) = tokio::sync::mpsc::channel(2);
        let stopping = Arc::new(AtomicBool::new(false));
        let thread = spawn_callback_thread(
            Weak::new(),
            Arc::new(Mutex::new(callbacks)),
            stopping.clone(),
            rx,
        )
        .unwrap();
        let worker = CallbackWorker {
            stopping: stopping.clone(),
            forwarder: runtime.spawn(std::future::pending::<()>()).abort_handle(),
            thread,
            queue: tx.downgrade(),
        };
        tx.blocking_send(CallbackDispatch::Changed(IOS_EVENT_CHANGED))
            .unwrap();
        calls_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        tx.blocking_send(CallbackDispatch::Changed(IOS_EVENT_CHANGED))
            .unwrap();

        let stop = std::thread::spawn(move || worker.stop());
        runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(5), async {
                while !stopping.load(Ordering::Acquire) {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
        });
        assert!(
            !stop.is_finished(),
            "stop returned while a foreign callback was active"
        );
        drop(resume_tx);
        stop.join().unwrap();
        assert!(calls_rx.try_recv().is_err(), "queued callback fired during shutdown");
    }

    #[test]
    fn slow_mobile_callback_retains_a_burst_larger_than_the_callback_queue() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = Runtime::new().unwrap();
        let (mobile, peer) = runtime.block_on(async {
            let fixture = |name: &str, platform| {
                let mut config =
                    EngineConfig::default_for(dir.path().join(name), name.into(), platform);
                config.bind_addr = SocketAddr::from(([127, 0, 0, 1], 0));
                config.enable_mdns = false;
                config.enable_iroh = false;
                config.url_previews_enabled = false;
                config
            };
            let mobile = UniSyncEngine::start(fixture("Mobile", PlatformKind::Android))
                .await
                .unwrap();
            let peer = UniSyncEngine::start(fixture("Peer", PlatformKind::MacOs))
                .await
                .unwrap();
            let offer = mobile
                .start_pairing_acceptor(PairingMode::Pin6, 30)
                .unwrap();
            peer.pair_with_pin(mobile.local_quic_addr(), &offer.pin6.unwrap())
                .await
                .unwrap();
            peer.connect_peer_quic(mobile.device_id(), mobile.local_quic_addr())
                .await
                .unwrap();
            (mobile, peer)
        });
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (resume_tx, resume_rx) = std::sync::mpsc::channel();
        let (callback_tx, callback_rx) = std::sync::mpsc::channel();
        let first = AtomicBool::new(true);
        let resume_rx = Mutex::new(resume_rx);
        let callbacks = EventCallbacks {
            on_remote_paste: Some(Arc::new(move |json| {
                if first.swap(false, Ordering::Relaxed) {
                    let _ = entered_tx.send(());
                    let _ = resume_rx.lock().unwrap().recv();
                }
                let record: serde_json::Value = serde_json::from_str(&json).unwrap();
                let id = Uuid::parse_str(record["id"].as_str().unwrap()).unwrap();
                let _ = callback_tx.send(id);
            })),
            ..Default::default()
        };
        let mut arrivals = mobile.subscribe_reliable();
        let worker = forward_events(&runtime, &mobile, Arc::new(Mutex::new(callbacks))).unwrap();

        const CAPTURES: usize = 320;
        let capture = |index| {
            runtime
                .block_on(peer.capture_local_text(
                    format!("Synthetic mobile callback {index}"),
                    None,
                    None,
                    &ClipboardProbe::default(),
                ))
                .unwrap()
                .expect("fixture capture should persist")
                .id
        };
        let first_id = capture(0);
        entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let captured: std::collections::HashSet<_> = std::iter::once(first_id)
            .chain((1..CAPTURES).map(capture))
            .collect();
        assert_eq!(captured.len(), CAPTURES);

        // Observe the engine's actual order independently of the native callback worker.
        let expected = runtime.block_on(async {
            let mut expected = Vec::with_capacity(CAPTURES);
            tokio::time::timeout(Duration::from_secs(20), async {
                while expected.len() < CAPTURES {
                    match arrivals.recv().await.expect("engine event stream closed") {
                        ReliableEngineEvent::Event(event) => {
                            if let EngineEvent::RemotePasteReceived(record) = *event {
                                expected.push(record.id);
                            }
                        }
                        ReliableEngineEvent::UrgentLagged { skipped } => {
                            panic!("lost {skipped} urgent events under callback backpressure");
                        }
                        ReliableEngineEvent::NonUrgentLagged { .. } => {}
                    }
                }
            })
            .await
            .expect("all remote arrivals should reach the receiving engine");
            let queue = worker.queue.upgrade().unwrap();
            tokio::time::timeout(Duration::from_secs(5), async {
                while queue.capacity() != 0 {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("callback queue should fill before the blocked callback is released");
            expected
        });
        assert_eq!(
            expected.iter().copied().collect::<std::collections::HashSet<_>>(),
            captured
        );
        resume_tx.send(()).unwrap();

        let deadline = Instant::now() + Duration::from_secs(10);
        for id in expected {
            assert_eq!(
                callback_rx.recv_timeout(deadline.saturating_duration_since(Instant::now())),
                Ok(id),
                "missing or out-of-order callback for {id}"
            );
        }
        worker.stop();
        assert!(callback_rx.try_recv().is_err(), "duplicate remote callback");
        mobile.shutdown();
        peer.shutdown();
    }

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
        let id = unsafe {
            match read_c_str(id) {
                CStrInput::Valid(s) => s.parse().ok(),
                _ => None,
            }
        };
        if let Some(sender) = IOS_EVENTS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            let _ = sender.send((kind, id));
        }
    }

    #[test]
    fn c_abi_validation_parity_exports_and_low_memory_runtime() {
        let _fixture = FIXTURE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();

        // NULL data_dir rejected explicitly instead of opening CWD
        let null_start: serde_json::Value = serde_json::from_str(&take(unsafe {
            unisync_ffi_start_ios_with_options(std::ptr::null(), std::ptr::null(), 0, None, true)
        }))
        .unwrap();
        assert_eq!(null_start["ok"], false);

        // Invalid UTF-8 rejected explicitly
        let bad_utf8: [u8; 3] = [0xff, 0xfe, 0x00];
        let bad_resp: serde_json::Value = serde_json::from_str(&take(unsafe {
            unisync_ffi_start_ios_with_options(
                bad_utf8.as_ptr().cast::<c_char>(),
                std::ptr::null(),
                0,
                None,
                true,
            )
        }))
        .unwrap();
        assert_eq!(bad_resp["ok"], false);

        // Start in low_memory extension mode
        let prof = dir.path().join("ext-profile");
        let prof_c = CString::new(prof.to_str().unwrap()).unwrap();
        let name_c = CString::new("iOS Share Ext").unwrap();
        let started = data(take(unsafe {
            unisync_ffi_start_ios_with_options(prof_c.as_ptr(), name_c.as_ptr(), 0, None, true)
        }));
        assert!(started["device_id"].as_str().is_some());
        let _stop = StopEngine;

        // Re-starting while already running returns full engine info + already_running=true
        let again = data(take(unsafe {
            unisync_ffi_start_ios_with_options(prof_c.as_ptr(), name_c.as_ptr(), 0, None, true)
        }));
        assert_eq!(again["already_running"], true);
        assert_eq!(again["device_id"], started["device_id"]);

        // A start naming another profile is refused instead of answered by this one.
        let other_c = CString::new("another-unisync-profile").unwrap();
        let other: serde_json::Value = serde_json::from_str(&take(unsafe {
            unisync_ffi_start_ios_with_options(other_c.as_ptr(), name_c.as_ptr(), 0, None, true)
        }))
        .unwrap();
        assert_eq!(other["ok"], false);

        // Capture text + test new C-ABI parity exports: edit_text, set_tags, set_ocr_text,
        // delete_item, restore_item, set_device_name, configure_relay, start_pairing(qr=true)
        let text_c = CString::new("Original FFI text").unwrap();
        let item = data(take(unsafe {
            unisync_ffi_capture_text(text_c.as_ptr(), std::ptr::null(), std::ptr::null())
        }));
        let id_c = CString::new(item["id"].as_str().unwrap()).unwrap();

        let edited_c = CString::new("Updated FFI text").unwrap();
        assert_eq!(
            data(take(unsafe {
                unisync_ffi_edit_text(id_c.as_ptr(), edited_c.as_ptr(), std::ptr::null())
            }))["edited"],
            true
        );

        let tags_c = CString::new(r#"["mobile","work"]"#).unwrap();
        assert_eq!(
            data(take(unsafe {
                unisync_ffi_set_tags(id_c.as_ptr(), tags_c.as_ptr())
            }))["updated"],
            true
        );

        let ocr_c = CString::new("Extracted OCR text").unwrap();
        assert_eq!(
            data(take(unsafe {
                unisync_ffi_set_ocr_text(id_c.as_ptr(), ocr_c.as_ptr())
            }))["updated"],
            true
        );

        assert_eq!(
            data(take(unsafe {
                unisync_ffi_delete_item(id_c.as_ptr(), false)
            }))["deleted"],
            true
        );
        assert_eq!(
            data(take(unsafe { unisync_ffi_restore_item(id_c.as_ptr()) }))["restored"],
            true
        );

        let renamed_c = CString::new("Prabesh iPhone").unwrap();
        assert_eq!(
            data(take(unsafe {
                unisync_ffi_set_device_name(renamed_c.as_ptr())
            }))["device_name"],
            "Prabesh iPhone"
        );

        let relay_c = CString::new("http://127.0.0.1:1").unwrap();
        assert_eq!(
            data(take(unsafe {
                unisync_ffi_configure_relay(relay_c.as_ptr(), std::ptr::null())
            }))["updated"],
            true
        );
        assert_eq!(
            data(take(unsafe {
                unisync_ffi_configure_relay(std::ptr::null(), std::ptr::null())
            }))["updated"],
            true
        );

        let qr_offer = data(take(unisync_ffi_start_pairing(true)));
        assert!(qr_offer["qr_uri"]
            .as_str()
            .is_some_and(|u| u.starts_with("unisync://pair/v1/")));
    }

    #[test]
    fn ios_c_abi_pairs_and_materializes_typed_clipboard_bytes() {
        let _fixture = FIXTURE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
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
        *IOS_EVENTS.lock().unwrap_or_else(|e| e.into_inner()) = Some(event_sender);
        let callbacks = Arc::new(Mutex::new(EventCallbacks {
            on_remote_paste: None,
            on_state_change: None,
            on_ios_event: Some(on_ios_event),
        }));
        let callback_worker = forward_events(&rt, &ios, callbacks.clone()).unwrap();
        *lock_pairing() = Some(Arc::downgrade(&ios));
        *lock_slot() = Some(MobileRuntime {
            rt,
            engine: ios.clone(),
            callbacks,
            callback_worker,
            data_dir: ios_profile.clone(),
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
            let guard = lock_slot();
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
        let no_link = CString::new("").unwrap();
        let details = data(take(unsafe {
            unisync_ffi_pairing_join_details(no_link.as_ptr())
        }));
        assert_eq!(details["leaves_circle"], false);
        assert_eq!(details["device_name"], serde_json::Value::Null);
        // A confirmation of a Circle this device is not in changes nothing.
        let before = ios.circle_snapshot();
        let other = CString::new("another circle").unwrap();
        let refused: serde_json::Value = serde_json::from_str(&take(unsafe {
            unisync_ffi_join_with_pin(address.as_ptr(), pin.as_ptr(), true, other.as_ptr())
        }))
        .unwrap();
        assert_eq!(refused["ok"], false);
        assert!(refused["error"]
            .as_str()
            .unwrap()
            .starts_with("Your Circle changed."));
        assert_eq!(ios.circle_snapshot(), before);
        let circle = CString::new(details["circle"].as_str().unwrap()).unwrap();
        let joined = data(take(unsafe {
            unisync_ffi_join_with_pin(address.as_ptr(), pin.as_ptr(), false, circle.as_ptr())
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

        // Spilled >64 KiB text/HTML/RTF representations must hydrate in full via unisync_ffi_item_text.
        let spilled_text = format!("FFI-SPILLED-{}", "z".repeat(80 * 1024));
        let spilled_html = format!("<p>{}</p>", "h".repeat(70 * 1024));
        let spilled_rtf = B64.encode(format!(r"{{\rtf1 {}}}", "r".repeat(70 * 1024)).as_bytes());
        let spilled = capture_text(
            &spilled_text,
            Some(&spilled_html),
            Some(&spilled_rtf),
            &["public.html", "public.rtf"],
        );
        let spilled_id = CString::new(spilled["id"].as_str().unwrap()).unwrap();
        let spilled_full = data(take(unsafe { unisync_ffi_item_text(spilled_id.as_ptr()) }));
        assert_eq!(spilled_full["text"], spilled_text);
        assert_eq!(spilled_full["html"], spilled_html);
        assert_eq!(spilled_full["rtf_b64"], spilled_rtf);
        assert_eq!(
            capture_text("https://example.test/ios", None, None, &["public.url"])["primary_type"],
            "Url"
        );
        assert_eq!(
            capture_text("Private fixture", None, None, &["com.unisync.origin"])["suppressed"],
            true
        );

        let image = B64
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=")
            .unwrap();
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
            let guard = lock_slot();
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
        *IOS_EVENTS.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    #[test]
    fn android_clipboard_keeps_types_and_stages_original_bytes() {
        let _fixture = FIXTURE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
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
        let callbacks = Arc::new(Mutex::new(EventCallbacks::default()));
        let callback_worker = forward_events(&rt, &engine, callbacks.clone()).unwrap();
        *lock_slot() = Some(MobileRuntime {
            rt,
            engine: engine.clone(),
            callbacks,
            callback_worker,
            data_dir: dir.path().join("profile"),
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
        assert_eq!(text["text_spilled"], false);
        let link = data(core_bridge::capture_text(
            "https://example.test/synthetic".into(),
            None,
            None,
            false,
        ));
        assert_eq!(link["primary_type"], "Url");

        let long = "Long clipboard text ".repeat(5000);
        let clip = data(core_bridge::capture_text(long.clone(), None, None, false));
        let id = clip["id"].as_str().unwrap();
        assert_eq!(clip["text_spilled"], true);
        assert_eq!(data(core_bridge::item_text(id))["text"], long);
        let record = engine.storage().get_item(id.parse().unwrap()).unwrap().unwrap();
        let blob = record.representations[0].blob_ref.as_ref().unwrap();
        engine.blob_store().delete_blob(&blob.blob_hash).unwrap();
        assert_eq!(serde_json::from_str::<serde_json::Value>(&core_bridge::item_text(id)).unwrap()["ok"], false);

        let png = B64
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=")
            .unwrap();
        let image = data(core_bridge::capture_image(
            png.clone(),
            "image/png".into(),
            None,
        ));
        assert_eq!(image["primary_type"], "Image");
        assert_eq!(image["mime_type"], "image/png");
        let id = image["id"].as_str().unwrap();
        assert_eq!(core_bridge::cached_image_component(id, -1, 1000).as_ref(), Some(&png));
        assert!(core_bridge::cached_image_component(id, -1, 8).is_none());
        assert!(core_bridge::cached_image_component(id, 0, 1000).is_none());
        let image_path = dir.path().join("materialized.png");
        let image_download = data(core_bridge::pull_blob(
            image["id"].as_str().unwrap().into(),
            image_path.to_str().unwrap().into(),
            true,
        ));
        assert_eq!(image_download["path"], image_path.to_str().unwrap());
        assert_eq!(std::fs::read(&image_path).unwrap(), png);

        // capture_image_file reads directly from disk without JNI ByteArray copy (distinct PNG to avoid 5s dedup)
        let second_png = B64
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAIAAAABCAQAAABeK7cBAAAAC0lEQVR42mNkAAIAAAoAAv/lxKUAAAAASUVORK5CYII=")
            .unwrap();
        let second_image_path = dir.path().join("second.png");
        std::fs::write(&second_image_path, &second_png).unwrap();
        let image_from_file = data(core_bridge::capture_image_file(
            second_image_path.to_str().unwrap().into(),
            "image/png".into(),
            Some("Android".into()),
            false,
        ));
        assert_eq!(image_from_file["primary_type"], "Image");
        assert_eq!(image_from_file["mime_type"], "image/png");
        let interrupted: serde_json::Value = serde_json::from_str(&core_bridge::capture_screenshot(
            png.clone(), "image/png".into(), true, None, || -1,
        )).unwrap();
        assert_eq!(interrupted["ok"], false);
        let local = data(core_bridge::capture_screenshot(png.clone(), "image/png".into(), false, None, || 0));
        assert_eq!(local["primary_type"], "Image");
        let scroll_path = dir.path().join("scroll.png");
        let mut long_scroll = png.clone();
        long_scroll.resize(MAX_ANDROID_IMAGE_BYTES + 7, 0x22);
        std::fs::write(&scroll_path, &long_scroll).unwrap();
        let scroll = data(core_bridge::capture_screenshot_file(
            scroll_path.to_str().unwrap().into(), "image/png".into(), false, Some(png.clone()),
            Some(Uuid::parse_str(local["id"].as_str().unwrap()).unwrap()), || 1_730_000_000_000,
        ));
        assert_eq!(scroll["copied_ms"], 1_730_000_000_000u64);
        assert_eq!(scroll["total_size_bytes"], long_scroll.len());
        assert_eq!(scroll["thumbnail_b64"], B64.encode(&png));
        let original = dir.path().join("scroll-original.png");
        data(core_bridge::pull_blob_to_file(
            scroll["id"].as_str().unwrap().into(), original.to_str().unwrap().into(),
        ));
        assert_eq!(std::fs::read(original).unwrap(), long_scroll);
        std::fs::File::create(&scroll_path).unwrap().set_len(MAX_FFI_IMAGE_BYTES as u64 + 1).unwrap();
        let too_large: serde_json::Value = serde_json::from_str(&core_bridge::capture_screenshot_file(
            scroll_path.to_str().unwrap().into(), "image/png".into(), false, None, None, || 0,
        )).unwrap();
        assert_eq!(too_large["ok"], false);
        let bundle = data(core_bridge::capture_files(vec![image_path.clone(), second_image_path], None, true));
        let bundle_id = bundle["id"].as_str().unwrap();
        let entry = bundle["file_entries"].as_array().unwrap().iter()
            .position(|entry| entry["relative_path"] == "second.png").unwrap() as i32;
        assert_eq!(core_bridge::cached_image_component(bundle_id, entry, 1000), Some(second_png));
        assert!(core_bridge::cached_image_component(bundle_id, 2, 1000).is_none());
        data(core_bridge::delete_item(bundle_id.into(), true));
        assert!(core_bridge::cached_image_component(bundle_id, entry, 1000).is_none());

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

        let notes = owned.join("notes.txt");
        std::fs::write(&notes, b"notes").unwrap();
        let pinned = data(core_bridge::capture_files(
            vec![readme.clone(), notes.clone()],
            None,
            true,
        ));
        assert_eq!(pinned["retained_paths"], serde_json::json!([readme]));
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

    #[test]
    fn keychain_c_abi_vault_migrates_legacy_identity_and_hydrates_80kib_text() {
        let _fixture = FIXTURE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        static KEYCHAIN_MEM: Mutex<Option<Vec<u8>>> = Mutex::new(None);
        *KEYCHAIN_MEM.lock().unwrap_or_else(|e| e.into_inner()) = None;

        unsafe extern "C" fn mock_load(out_ptr: *mut *mut u8, out_len: *mut usize) -> i32 {
            let guard = KEYCHAIN_MEM.lock().unwrap_or_else(|e| e.into_inner());
            let Some(bytes) = guard.as_ref() else {
                return 1;
            };
            let mut boxed = bytes.clone().into_boxed_slice();
            let len = boxed.len();
            let ptr = boxed.as_mut_ptr();
            std::mem::forget(boxed);
            *out_ptr = ptr;
            *out_len = len;
            0
        }

        unsafe extern "C" fn mock_save(ptr: *const u8, len: usize) -> i32 {
            if ptr.is_null() || len == 0 {
                return -1;
            }
            let bytes = std::slice::from_raw_parts(ptr, len).to_vec();
            *KEYCHAIN_MEM.lock().unwrap_or_else(|e| e.into_inner()) = Some(bytes);
            0
        }

        unsafe extern "C" fn mock_free(ptr: *mut u8, len: usize) {
            if !ptr.is_null() {
                let slice_ptr = std::ptr::slice_from_raw_parts_mut(ptr, len);
                let _ = Box::from_raw(slice_ptr);
            }
        }

        struct ClearVault;
        impl Drop for ClearVault {
            fn drop(&mut self) {
                unsafe {
                    let _ = take(unisync_ffi_register_keychain_vault(None, None, None));
                }
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join("ios-vault-profile");
        std::fs::create_dir_all(&profile).unwrap();

        // Seed a legacy plaintext identity.vault before registering Keychain callbacks.
        let legacy_path = profile.join("identity.vault");
        let legacy_id = PlatformSecretVault::new(&legacy_path)
            .load_or_create_identity()
            .unwrap();
        assert!(legacy_path.is_file());

        // Partial callback set must be rejected explicitly.
        let bad: serde_json::Value = serde_json::from_str(&take(unsafe {
            unisync_ffi_register_keychain_vault(Some(mock_load), None, None)
        }))
        .unwrap();
        assert_eq!(bad["ok"], false);

        // Register all 3 callbacks and start engine -> must migrate legacy file into Keychain and erase it.
        assert_eq!(
            data(take(unsafe {
                unisync_ffi_register_keychain_vault(
                    Some(mock_load),
                    Some(mock_save),
                    Some(mock_free),
                )
            }))["registered"],
            true
        );
        let _clear_vault = ClearVault;

        let prof_c = CString::new(profile.to_str().unwrap()).unwrap();
        let name_c = CString::new("iPhone Vault").unwrap();
        let started = data(take(unsafe {
            unisync_ffi_start_ios_with_options(prof_c.as_ptr(), name_c.as_ptr(), 0, None, true)
        }));
        let _stop = StopEngine;

        assert_eq!(started["device_id"], legacy_id.device_id().to_hex());
        assert!(
            !legacy_path.exists(),
            "legacy plaintext identity.vault must be securely erased after Keychain migration"
        );
        assert!(
            KEYCHAIN_MEM
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_some(),
            "Keychain callback must hold migrated secrets"
        );

        // Capture an 80 KiB spilled text + HTML clip and verify unisync_ffi_item_text hydrates all 80 KiB!
        let large_text = format!("HEAD-{}-TAIL", "Z".repeat(80 * 1024));
        let large_html = format!("<div>{large_text}</div>");
        let input_c = CString::new(
            serde_json::json!({
                "text": large_text,
                "html": large_html,
                "formats": ["public.utf8-plain-text", "public.html"],
            })
            .to_string(),
        )
        .unwrap();
        let captured = data(take(unsafe {
            unisync_ffi_capture_ios_text(input_c.as_ptr())
        }));
        let id_c = CString::new(captured["id"].as_str().unwrap()).unwrap();
        let hydrated = data(take(unsafe { unisync_ffi_item_text(id_c.as_ptr()) }));
        assert_eq!(hydrated["text"].as_str(), Some(large_text.as_str()));
        assert_eq!(hydrated["html"].as_str(), Some(large_html.as_str()));

        // Stop and restart with no identity.vault on disk -> must reload exact same identity from Keychain!
        let _ = take(unisync_ffi_stop_engine());
        let restarted = data(take(unsafe {
            unisync_ffi_start_ios_with_options(prof_c.as_ptr(), name_c.as_ptr(), 0, None, true)
        }));
        assert_eq!(restarted["device_id"], legacy_id.device_id().to_hex());
        assert!(!legacy_path.exists());
    }

    #[test]
    fn wrapped_file_secret_vault_migrates_legacy_file_and_rejects_tampering() {
        struct AeadTestCipher([u8; 32]);
        impl VaultCipher for AeadTestCipher {
            fn protect(&self, plaintext: &[u8]) -> Result<Vec<u8>, CryptoError> {
                unisync_core::chacha_seal(&self.0, b"unisync-vault-test", plaintext)
            }

            fn unprotect(&self, ciphertext: &[u8]) -> Result<Vec<u8>, CryptoError> {
                unisync_core::chacha_open(&self.0, b"unisync-vault-test", ciphertext)
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let legacy_path = dir.path().join("identity.vault");
        let sealed_path = dir.path().join("identity.vault.sealed");
        let legacy_id = PlatformSecretVault::new(&legacy_path)
            .load_or_create_identity()
            .unwrap();

        let vault = WrappedFileSecretVault::new(
            sealed_path.clone(),
            legacy_path.clone(),
            Arc::new(AeadTestCipher([0x42; 32])),
        );
        let loaded = vault
            .load_secrets()
            .expect("migrate legacy file")
            .expect("secrets present");
        assert_eq!(
            unisync_core::DeviceIdentity::from_secrets(loaded).device_id(),
            legacy_id.device_id()
        );
        assert!(sealed_path.is_file());
        assert!(!legacy_path.exists());

        // Tamper with sealed file -> must fail authentication cleanly.
        let mut raw = std::fs::read(&sealed_path).unwrap();
        let last = raw.len() - 1;
        raw[last] ^= 0xFF;
        std::fs::write(&sealed_path, &raw).unwrap();
        assert!(vault.load_secrets().is_err());
    }

    /// The upgrade cases from 0.12.x: a secure vault, a legacy file, both the same and both
    /// different. Nothing is erased unless the kept identity opens the database.
    #[test]
    fn upgrading_keeps_the_identity_that_opens_the_database() {
        struct PlainCipher;
        impl VaultCipher for PlainCipher {
            fn protect(&self, plaintext: &[u8]) -> Result<Vec<u8>, CryptoError> {
                Ok(plaintext.to_vec())
            }
            fn unprotect(&self, ciphertext: &[u8]) -> Result<Vec<u8>, CryptoError> {
                Ok(ciphertext.to_vec())
            }
        }
        fn identity() -> StoredSecrets {
            let dir = tempfile::tempdir().unwrap();
            PlatformSecretVault::new(dir.path().join("identity.vault"))
                .load_or_create_identity()
                .unwrap()
                .secrets()
                .clone()
        }
        // A profile whose database belongs to `owner`, with the given secure and legacy copies.
        fn profile(
            owner: &StoredSecrets,
            sealed: Option<&StoredSecrets>,
            legacy: Option<&StoredSecrets>,
        ) -> (tempfile::TempDir, WrappedFileSecretVault) {
            let dir = tempfile::tempdir().unwrap();
            let legacy_path = dir.path().join("identity.vault");
            let vault = WrappedFileSecretVault::new(
                dir.path().join("identity.vault.sealed"),
                legacy_path.clone(),
                Arc::new(PlainCipher),
            );
            drop(
                unisync_core::Storage::open(dir.path().join("unisync.db"), &owner.db_master_key)
                    .unwrap(),
            );
            if let Some(secrets) = sealed {
                vault.save_secrets(secrets).unwrap();
            }
            if let Some(secrets) = legacy {
                PlatformSecretVault::new(&legacy_path)
                    .save_secrets(secrets)
                    .unwrap();
            }
            (dir, vault)
        }
        let (mine, other) = (identity(), identity());

        let (_dir, vault) = profile(&mine, Some(&mine), None);
        assert_eq!(select_identity(_dir.path(), &vault), Ok(true));

        let (dir, vault) = profile(&mine, None, Some(&mine));
        assert_eq!(select_identity(dir.path(), &vault), Ok(true));
        assert!(!dir.path().join("identity.vault").is_file());
        assert!(same_secrets(&vault.load_secrets().unwrap().unwrap(), &mine));

        let (dir, vault) = profile(&mine, Some(&mine), Some(&mine));
        assert_eq!(select_identity(dir.path(), &vault), Ok(true));
        assert!(!dir.path().join("identity.vault").is_file());

        let (dir, vault) = profile(&mine, Some(&other), Some(&mine));
        assert_eq!(select_identity(dir.path(), &vault), Ok(false));
        assert!(dir.path().join("identity.vault").is_file());
        assert!(dir.path().join("identity.vault.sealed").is_file());

        // A legacy file that does not open the database is neither migrated nor erased.
        let (dir, vault) = profile(&mine, None, Some(&other));
        assert!(select_identity(dir.path(), &vault).is_err());
        assert!(dir.path().join("identity.vault").is_file());
        assert!(!dir.path().join("identity.vault.sealed").is_file());

        // No identity at all: an error, not a new identity beside the old history.
        let (dir, vault) = profile(&mine, None, None);
        assert!(select_identity(dir.path(), &vault).is_err());
        assert!(!dir.path().join("identity.vault.sealed").is_file());
        assert!(platform_vault_required(dir.path()));
    }

    #[test]
    fn a_sealed_copy_with_other_keys_keeps_the_legacy_identity_file() {
        /// Returns a different identity from the one it was asked to seal.
        struct WrongCipher(Vec<u8>);
        impl VaultCipher for WrongCipher {
            fn protect(&self, plaintext: &[u8]) -> Result<Vec<u8>, CryptoError> {
                Ok(plaintext.to_vec())
            }
            fn unprotect(&self, _: &[u8]) -> Result<Vec<u8>, CryptoError> {
                Ok(self.0.clone())
            }
        }
        let other = tempfile::tempdir().unwrap();
        let wrong = PlatformSecretVault::new(other.path().join("identity.vault"))
            .load_or_create_identity()
            .unwrap();
        let mut encoded = Vec::new();
        ciborium::into_writer(wrong.secrets(), &mut encoded).unwrap();

        let dir = tempfile::tempdir().unwrap();
        let legacy_path = dir.path().join("identity.vault");
        PlatformSecretVault::new(&legacy_path)
            .load_or_create_identity()
            .unwrap();
        let vault = WrappedFileSecretVault::new(
            dir.path().join("identity.vault.sealed"),
            legacy_path.clone(),
            Arc::new(WrongCipher(encoded)),
        );
        assert!(vault.load_secrets().is_err());
        assert!(legacy_path.is_file());
    }

    #[test]
    fn workspace_ffi_rejects_malformed_input_and_stale_or_hidden_ids() {
        let _guard = FIXTURE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        data(core_bridge::start_engine(
            dir.path().to_string_lossy().into_owned(),
            "Workspace Test".into(),
            PlatformKind::Ios,
            0,
            None,
            None,
        ));
        let _stop = StopEngine;
        let request = |op: &str, args: &str| -> serde_json::Value {
            let op = CString::new(op).unwrap();
            let args = CString::new(args).unwrap();
            serde_json::from_str(&take(unsafe {
                unisync_ffi_workspace(op.as_ptr(), args.as_ptr())
            }))
            .unwrap()
        };
        assert_eq!(request("workspace.summary", "{}")["data"]["spaces"], false);
        for invalid in ["[]", "invalid-private-argument", "null"] {
            let reply = request("workspace.summary", invalid);
            assert_eq!(reply["ok"], false);
            assert!(!reply.to_string().contains(invalid));
        }
        assert_eq!(request("workspace.unknown", "{}")["ok"], false);
        let captured = data(core_bridge::capture_text(
            "Synthetic personal clip".into(),
            None,
            None,
            false,
        ));
        let id = captured["id"].as_str().unwrap();
        let args = serde_json::json!({"item_id": id}).to_string();
        let (engine, handle) = {
            let guard = lock_slot();
            let runtime = guard.as_ref().unwrap();
            (runtime.engine.clone(), runtime.rt.handle().clone())
        };
        let missing_receipt = serde_json::json!({
            "item_id": id,
            "device_id": engine.device_id().to_hex(),
            "transfer_id": Uuid::now_v7(),
        });
        let rejected = request("workspace.sync", &missing_receipt.to_string());
        assert_eq!(rejected["ok"], false);
        assert!(rejected["error"].as_str().unwrap().contains("file transfer"));
        engine.set_spaces_enabled(true).unwrap();
        let share = serde_json::json!({"item_id": id, "ticket": captured["capture_ticket"], "tags": ["synthetic"]}).to_string();
        engine.set_active_space_scope(unisync_core::SpaceScope::Work).unwrap();
        assert_eq!(request("workspace.visible", &args)["ok"], false);
        assert_eq!(request("share.delivery", &args)["ok"], false);
        assert_eq!(request("share.delivery", &share)["ok"], true);
        assert_eq!(request("share.tag", &share)["ok"], true);
        assert_eq!(request("share.tag", &share)["ok"], false);
        handle
            .block_on(engine.bridge_clip_once(
                Uuid::parse_str(id).unwrap(),
                unisync_protocol::SpaceId::Work,
                900,
            ))
            .unwrap();
        engine
            .set_active_space_scope(unisync_core::SpaceScope::Work)
            .unwrap();
        assert_eq!(request("workspace.visible", &args)["ok"], true);
        engine.set_work_safe(true).unwrap();
        assert_eq!(request("share.delivery", &share)["ok"], false);
        assert_eq!(request("workspace.visible", &args)["ok"], false);
        assert_eq!(request("workspace.sync", &args)["ok"], false);
        for rejected in [
            core_bridge::delete_item(id.into(), false),
            core_bridge::edit_text(id.into(), "blocked".into(), None),
            core_bridge::set_pinned(id.into(), true),
            core_bridge::set_tags(id.into(), "[]".into()),
            core_bridge::set_ocr_text(id.into(), "blocked".into()),
            core_bridge::clipboard_delivery_status(id.into()),
        ] {
            assert_eq!(serde_json::from_str::<serde_json::Value>(&rejected).unwrap()["ok"], false);
        }
        assert_eq!(
            data(core_bridge::search_items(None, false, 10)),
            serde_json::json!([])
        );
        assert!(!core_bridge::item_text(id).contains("Synthetic personal clip"));
        assert_eq!(
            data(core_bridge::promote_item(id.to_string()))["promoted"],
            false
        );
        engine.set_work_safe(false).unwrap();
        engine.set_spaces_enabled(false).unwrap();
        assert_eq!(request("workspace.visible", &args)["ok"], true);
        data(core_bridge::delete_item(id.to_string(), true));
        assert_eq!(request("workspace.visible", &args)["ok"], false);
    }

    #[test]
    fn ffi_promote_item_reorders_history_without_duplication_and_exposes_updated_device_id() {
        let _fixture = FIXTURE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let prof_c = CString::new(dir.path().to_str().unwrap()).unwrap();
        let name_c = CString::new("iPhone Promote").unwrap();
        let started = data(take(unsafe {
            unisync_ffi_start_ios_with_options(prof_c.as_ptr(), name_c.as_ptr(), 0, None, false)
        }));
        let _stop = StopEngine;
        let self_device_id = started["device_id"].as_str().unwrap().to_string();

        let cap1 = data(core_bridge::capture_text(
            "Older first clip".into(),
            None,
            Some("Notes".into()),
            false,
        ));
        let first_id = cap1["id"].as_str().unwrap().to_string();

        std::thread::sleep(std::time::Duration::from_millis(15));

        let cap2 = data(core_bridge::capture_text(
            "Newer second clip".into(),
            None,
            Some("Safari".into()),
            false,
        ));
        let second_id = cap2["id"].as_str().unwrap().to_string();

        let before = data(core_bridge::search_items(None, false, 10));
        let before_arr = before.as_array().unwrap();
        assert_eq!(before_arr.len(), 2);
        assert_eq!(before_arr[0]["id"], second_id);
        assert_eq!(before_arr[1]["id"], first_id);

        data(core_bridge::set_pinned(first_id.clone(), true));
        data(core_bridge::set_pinned(first_id.clone(), false));
        data(core_bridge::delete_item(first_id.clone(), false));
        data(core_bridge::restore_item(first_id.clone()));
        let restored = data(core_bridge::search_items(None, false, 10));
        assert_eq!(restored[0]["id"], second_id);
        assert_eq!(restored[1]["id"], first_id);
        assert_eq!(restored[1]["copied_ms"], before_arr[1]["copied_ms"]);
        assert_eq!(restored[1]["copied_logical"], before_arr[1]["copied_logical"]);

        // Promote first clip via C-ABI unisync_ffi_promote_item
        let first_id_c = CString::new(first_id.as_str()).unwrap();
        let promoted = data(take(unsafe {
            unisync_ffi_promote_item(first_id_c.as_ptr())
        }));
        assert_eq!(promoted["promoted"], true);
        assert_eq!(promoted["item"]["id"], first_id);
        assert_eq!(promoted["item"]["updated_device_id"], self_device_id);
        assert_eq!(promoted["item"]["copied_ms"], promoted["item"]["updated_ms"]);
        assert!(
            promoted["item"]["updated_ms"].as_u64().unwrap()
                >= promoted["item"]["created_ms"].as_u64().unwrap()
        );

        let after = data(core_bridge::search_items(None, false, 10));
        let after_arr = after.as_array().unwrap();
        assert_eq!(after_arr.len(), 2, "FFI promote must not duplicate rows");
        assert_eq!(after_arr[0]["id"], first_id);
        assert_eq!(after_arr[1]["id"], second_id);

        // Unknown UUID returns promoted: false cleanly
        let missing_c = CString::new(Uuid::now_v7().to_string()).unwrap();
        let missing = data(take(unsafe {
            unisync_ffi_promote_item(missing_c.as_ptr())
        }));
        assert_eq!(missing["promoted"], false);
        assert!(missing["item"].is_null());
    }

    #[test]
    fn ffi_set_device_name_propagates_live_to_paired_peer_and_rejects_invalid_names() {
        let _fixture = FIXTURE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let peer_profile = dir.path().join("mac-peer");
        let mobile_profile = dir.path().join("android-mobile");

        let mut peer_cfg =
            EngineConfig::default_for(peer_profile, "PraBookPro".into(), PlatformKind::MacOs);
        peer_cfg.bind_addr = SocketAddr::from(([127, 0, 0, 1], 0));
        peer_cfg.enable_mdns = false;
        peer_cfg.enable_iroh = false;
        peer_cfg.url_previews_enabled = false;

        let rt = Runtime::new().unwrap();
        let mac = rt.block_on(UniSyncEngine::start(peer_cfg)).unwrap();
        let pin = mac
            .start_pairing_acceptor(PairingMode::Pin6, 120)
            .unwrap()
            .pin6
            .unwrap();

        let started: serde_json::Value = serde_json::from_str(&core_bridge::start_engine(
            mobile_profile.to_string_lossy().to_string(),
            "samsung SM-S928B".into(),
            PlatformKind::Android,
            0,
            None,
            None,
        ))
        .unwrap();
        assert_eq!(started["ok"], true);
        let _stop = StopEngine;
        let mobile_id = DeviceId::from_hex(started["data"]["device_id"].as_str().unwrap()).unwrap();

        let paired: serde_json::Value = serde_json::from_str(&core_bridge::pair_with_pin(
            mac.local_quic_addr().to_string(),
            pin,
        ))
        .unwrap();
        assert_eq!(paired["ok"], true, "pairing failed: {paired}");

        // Wait for live peer session on Mac before renaming via FFI (from this non-Tokio thread!).
        assert!(tokio::runtime::Handle::try_current().is_err());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while rt.block_on(mac.connected_peers()).is_empty() {
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for FFI mobile engine to connect to Mac peer"
            );
            std::thread::sleep(std::time::Duration::from_millis(30));
        }

        // Reject empty, control-char, and oversized (>256 byte) device names cleanly.
        for bad in ["", "   ", "Bad\nName", "Bad\x1bName", &"z".repeat(257)] {
            let resp: serde_json::Value =
                serde_json::from_str(&core_bridge::set_device_name(bad.into())).unwrap();
            assert_eq!(resp["ok"], false, "expected error for invalid name {bad:?}");
        }

        // Rename via FFI from non-Tokio thread -> must propagate LIVE to Mac peer immediately!
        let renamed_resp: serde_json::Value =
            serde_json::from_str(&core_bridge::set_device_name("Prabesh24Ultra".into())).unwrap();
        assert_eq!(renamed_resp["ok"], true, "rename failed: {renamed_resp}");
        assert_eq!(renamed_resp["data"]["device_name"], "Prabesh24Ultra");

        let status: serde_json::Value = serde_json::from_str(&core_bridge::get_status()).unwrap();
        assert_eq!(status["data"]["device_name"], "Prabesh24Ultra");

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !mac
            .active_members()
            .iter()
            .any(|m| m.device_id == mobile_id && m.device_name == "Prabesh24Ultra")
        {
            assert!(
                std::time::Instant::now() < deadline,
                "Mac peer did not receive live rename from FFI: {:?}",
                mac.active_members()
            );
            std::thread::sleep(std::time::Duration::from_millis(30));
        }

        mac.shutdown();
    }

    #[test]
    fn mobile_network_isolation_flags_keep_production_defaults_and_isolate_ui_tests() {
        assert!(!parse_env_flag(None));
        assert!(!parse_env_flag(Some("0")));
        assert!(!parse_env_flag(Some("false")));
        assert!(parse_env_flag(Some("1")));
        assert!(parse_env_flag(Some("true")));
        assert!(parse_env_flag(Some("YES")));

        let dir = tempfile::tempdir().unwrap();

        // Production / interactive Simulator QA default: binds 0.0.0.0:14129 with mDNS + iroh enabled.
        let mut prod = EngineConfig::default_for(
            dir.path().to_path_buf(),
            "UniSync iOS QA".into(),
            PlatformKind::Ios,
        );
        configure_mobile_network(&mut prod, 0, false, false, false);
        assert_eq!(
            prod.bind_addr,
            SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), DEFAULT_QUIC_PORT)
        );
        assert!(prod.enable_mdns);
        assert!(prod.enable_iroh);

        // Automated UI test isolation (UNISYNC_LOOPBACK_ONLY=1): binds ephemeral loopback port 0
        // and disables both real LAN mDNS broadcasting and public iroh relay dials.
        let mut isolated = EngineConfig::default_for(
            dir.path().to_path_buf(),
            "UniSync CI iPhone".into(),
            PlatformKind::Ios,
        );
        configure_mobile_network(&mut isolated, 0, true, false, false);
        assert_eq!(
            isolated.bind_addr,
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0)
        );
        assert!(!isolated.enable_mdns);
        assert!(!isolated.enable_iroh);

        // Selective disable flags leave non-disabled transports intact.
        let mut mdns_off =
            EngineConfig::default_for(dir.path().to_path_buf(), "iPhone".into(), PlatformKind::Ios);
        configure_mobile_network(&mut mdns_off, 15555, false, true, false);
        assert_eq!(
            mdns_off.bind_addr,
            SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 15555)
        );
        assert!(!mdns_off.enable_mdns);
        assert!(mdns_off.enable_iroh);
    }

    #[test]
    fn consume_otp_reports_whether_the_clip_was_deleted() {
        let _guard = FIXTURE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _stop = StopEngine;
        let dir = tempfile::tempdir().unwrap();
        let parse = |raw: String| -> serde_json::Value { serde_json::from_str(&raw).unwrap() };
        let started = parse(core_bridge::start_engine(
            dir.path().to_string_lossy().into_owned(),
            "Burn Test".into(),
            PlatformKind::Ios,
            0,
            None,
            None,
        ));
        assert_eq!(started["ok"], true);

        let message = parse(core_bridge::capture_otp(
            serde_json::json!({
                "raw_text": "Your GitHub verification code is 482910. Valid for 10 minutes.",
                "sender": "GitHub",
                "channel": "sms"
            })
            .to_string(),
        ));
        let copy = |text: &str| parse(core_bridge::capture_text(text.into(), None, None, false));
        let note = copy("Your Example verification code is 593021. Keep the rest of this note.");
        let bare = copy("604132");

        let burn = |item: &serde_json::Value| {
            let id = item["data"]["id"].as_str().expect("item id").to_string();
            let reply = parse(core_bridge::consume_otp(id.clone(), true));
            assert_eq!(reply["ok"], true, "{reply}");
            let kept = parse(core_bridge::item_text(&id))["ok"] == true;
            assert_eq!(reply["data"]["burned"], !kept, "{reply}");
            !kept
        };
        assert!(burn(&message), "a received code is deleted");
        assert!(!burn(&note), "a copied note is kept");
        burn(&bare);
    }

    #[test]
    fn ffi_otp_bridge_and_smart_lens_json_shapes() {
        let _guard = FIXTURE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _stop = StopEngine;
        let dir = tempfile::tempdir().unwrap();
        let started: serde_json::Value = serde_json::from_str(&core_bridge::start_engine(
            dir.path().to_string_lossy().into_owned(),
            "Mobile OTP Test".into(),
            PlatformKind::Ios,
            0,
            None,
            None,
        ))
        .unwrap();
        assert_eq!(started["ok"], true);

        // 1. Capture non-OTP returns ok=true, data=null
        let non_otp_input = serde_json::json!({
            "raw_text": "Your order #123456 shipped for $49.99",
            "channel": "sms"
        })
        .to_string();
        let non_otp_resp: serde_json::Value =
            serde_json::from_str(&core_bridge::capture_otp(non_otp_input)).unwrap();
        assert_eq!(non_otp_resp["ok"], true);
        assert!(non_otp_resp["data"].is_null());

        // 2. Capture WebOTP via C-ABI and verify JSON fields (otp_info, expires_at_ms, smart_lens, detected_entities)
        let otp_input = CString::new(
            serde_json::json!({
                "raw_text": "Your GitHub verification code is 482910. Valid for 10 minutes.\n@github.com #482910",
                "sender": "GitHub",
                "channel": "sms"
            })
            .to_string(),
        )
        .unwrap();
        let raw_ptr = unsafe { unisync_ffi_capture_otp(otp_input.as_ptr()) };
        assert!(!raw_ptr.is_null());
        let captured_str = unsafe { CStr::from_ptr(raw_ptr).to_string_lossy().into_owned() };
        unsafe { unisync_ffi_free_string(raw_ptr) };

        let captured: serde_json::Value = serde_json::from_str(&captured_str).unwrap();
        assert_eq!(captured["ok"], true);
        let item = &captured["data"];
        let item_id = item["id"].as_str().expect("item id").to_string();
        assert_eq!(item["preview_text"], "482910");
        assert_eq!(item["smart_lens"], "codes");
        assert_eq!(item["otp_info"]["normalized_code"], "482910");
        assert_eq!(item["otp_info"]["service_name"], "GitHub");
        assert_eq!(item["otp_info"]["domain_hint"], "github.com");
        assert_eq!(item["otp_info"]["channel"], "sms");
        assert!(item["expires_at_ms"].as_u64().is_some());
        assert!(item["detected_entities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "otp" && e["value"] == "482910"));

        // 3. list_active_otps via C-ABI returns the captured code
        let list_ptr = unisync_ffi_list_active_otps();
        let list_str = unsafe { CStr::from_ptr(list_ptr).to_string_lossy().into_owned() };
        unsafe { unisync_ffi_free_string(list_ptr) };
        let list_val: serde_json::Value = serde_json::from_str(&list_str).unwrap();
        assert_eq!(list_val["ok"], true);
        assert_eq!(list_val["data"].as_array().unwrap().len(), 1);

        // 4. consume_otp marks consumed_at_ms without deleting when burn=false
        let id_cstr = CString::new(item_id.clone()).unwrap();
        let consume_ptr = unsafe { unisync_ffi_consume_otp(id_cstr.as_ptr(), false) };
        let consume_str = unsafe { CStr::from_ptr(consume_ptr).to_string_lossy().into_owned() };
        unsafe { unisync_ffi_free_string(consume_ptr) };
        let consume_val: serde_json::Value = serde_json::from_str(&consume_str).unwrap();
        assert_eq!(consume_val["ok"], true);
        assert_eq!(consume_val["data"]["consumed"], true);
        assert_eq!(consume_val["data"]["burned"], false);

        let after_consume: serde_json::Value =
            serde_json::from_str(&core_bridge::list_active_otps()).unwrap();
        assert!(after_consume["data"][0]["otp_info"]["consumed_at_ms"]
            .as_u64()
            .is_some());

        // 5. dismiss_otp clears otp_info and suppresses sender when suppress_sender=true
        let dismiss_ptr = unsafe { unisync_ffi_dismiss_otp(id_cstr.as_ptr(), true) };
        let dismiss_str = unsafe { CStr::from_ptr(dismiss_ptr).to_string_lossy().into_owned() };
        unsafe { unisync_ffi_free_string(dismiss_ptr) };
        let dismiss_val: serde_json::Value = serde_json::from_str(&dismiss_str).unwrap();
        assert_eq!(dismiss_val["ok"], true);
        assert_eq!(dismiss_val["data"]["dismissed"], true);

        let after_dismiss: serde_json::Value =
            serde_json::from_str(&core_bridge::list_active_otps()).unwrap();
        assert!(after_dismiss["data"].as_array().unwrap().is_empty());

        // 6. get_otp_config & set_otp_config round-trip
        let cfg_ptr = unisync_ffi_get_otp_config();
        let cfg_str = unsafe { CStr::from_ptr(cfg_ptr).to_string_lossy().into_owned() };
        unsafe { unisync_ffi_free_string(cfg_ptr) };
        let cfg_val: serde_json::Value = serde_json::from_str(&cfg_str).unwrap();
        assert_eq!(cfg_val["ok"], true);
        assert!(cfg_val["data"]["suppressed_senders"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "GitHub"));

        let mut new_cfg = cfg_val["data"].clone();
        new_cfg["burn_after_paste"] = serde_json::json!(true);
        new_cfg["default_ttl_secs"] = serde_json::json!(180);
        let new_cfg_cstr = CString::new(new_cfg.to_string()).unwrap();
        let set_ptr = unsafe { unisync_ffi_set_otp_config(new_cfg_cstr.as_ptr()) };
        let set_str = unsafe { CStr::from_ptr(set_ptr).to_string_lossy().into_owned() };
        unsafe { unisync_ffi_free_string(set_ptr) };
        let set_val: serde_json::Value = serde_json::from_str(&set_str).unwrap();
        assert_eq!(set_val["ok"], true);
        assert_eq!(set_val["data"]["burn_after_paste"], true);
        assert_eq!(set_val["data"]["default_ttl_secs"], 180);

        // 7. Capture email/URL text and verify smart_lens + detected_entities in search_items
        let email_resp: serde_json::Value = serde_json::from_str(&core_bridge::capture_text(
            "Reach alice@unisync.org".into(),
            None,
            Some("Mail".into()),
            false,
        ))
        .unwrap();
        assert_eq!(email_resp["ok"], true);
        assert_eq!(email_resp["data"]["smart_lens"], "web_contacts");
        assert!(email_resp["data"]["detected_entities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "email" && e["action_url"] == "mailto:alice@unisync.org"));
    }
}
