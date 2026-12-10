use crate::clipboard_logic::{
    advertised_has_capturable_payload, is_attachment_record, normalize_existing_macos_paths,
    parse_raw_snapshot_frame, resolve_macos_snapshot_disposition, validate_and_resolve_image_write,
    MacosCaptureSelection, MacosPollerState, MacosRetryDisposition, MacosSnapshotDisposition,
    RemotePastePolicyDecision, DEFAULT_MAX_SAME_REV_RETRIES,
};
use crate::ffi;
use crate::PlatformError;
use serde::Deserialize;
use std::collections::HashMap;
use std::ffi::c_void;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};
use unisync_core::{
    evaluate_capture_policy, CaptureDecision, ClipboardDownloadMode, ClipboardProbe, EngineEvent,
    PrivacyPolicyConfig, SearchFilter, UniSyncEngine,
};
use unisync_desktop_clipboard::{AutomaticClipboardSync, ClipboardSyncEvents};
use unisync_protocol::{
    validate_relative_path, DeviceId, FileEntry, PasteRecord, PasteType, PlatformKind,
};
use uuid::Uuid;

const POLL_INTERVAL: Duration = Duration::from_millis(200);
const TORN_READ_RETRY_DELAY: Duration = Duration::from_millis(25);
const MAX_TORN_READ_RETRIES: usize = 3;

/// Default staging root for lazily pulled remote files: `~/Library/Caches/UniSync/staging`.
pub fn default_staging_root() -> PathBuf {
    if let Some(home) = std::env::var_os("HOME") {
        PathBuf::from(home)
            .join("Library")
            .join("Caches")
            .join("UniSync")
            .join("staging")
    } else {
        std::env::temp_dir().join("unisync-staging")
    }
}

/// Raw metadata probe returned from `NSPasteboard.general` without reading sensitive payload bytes.
#[derive(Debug, Clone)]
pub struct PasteboardProbeResult {
    pub before_change_count: i64,
    pub after_change_count: i64,
    pub torn_read: bool,
    pub probe: ClipboardProbe,
}

/// Captured raw image bytes and HiDPI pixel dimensions from `NSPasteboard`.
#[derive(Debug, Clone)]
pub struct CapturedImage {
    pub bytes: Vec<u8>,
    pub mime_type: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// Complete multi-representation snapshot captured from `NSPasteboard.general`.
#[derive(Debug, Clone)]
pub struct PasteboardSnapshot {
    pub before_change_count: i64,
    pub after_change_count: i64,
    pub torn_read: bool,
    pub probe: ClipboardProbe,
    pub plain_text: Option<String>,
    pub html: Option<String>,
    pub rtf: Option<Vec<u8>>,
    pub image: Option<CapturedImage>,
    pub file_paths: Vec<PathBuf>,
}

#[derive(Deserialize)]
struct RawProbeJson {
    before_change_count: i64,
    after_change_count: i64,
    torn_read: bool,
    advertised_formats: Vec<String>,
    source_app_id: Option<String>,
    source_app_name: Option<String>,
}

/// Returns the current `NSPasteboard.general.changeCount`.
pub fn current_change_count() -> i64 {
    unsafe { ffi::unisync_macos_pb_change_count() }
}

/// Probes ONLY pasteboard metadata (changeCount, advertised UTIs, source app attribution)
/// with before/after `changeCount` torn-read verification and without reading payload bytes.
pub fn probe_pasteboard() -> Result<PasteboardProbeResult, PlatformError> {
    let (status, buf) =
        ffi::call_swift_buf(|out_ptr, out_len| unsafe { ffi::unisync_macos_pb_probe(out_ptr, out_len) });
    if status != 0 {
        return Err(PlatformError::Pasteboard(format!(
            "probe failed (status {status}): {}",
            buf.to_string_lossy()
        )));
    }
    let raw: RawProbeJson = serde_json::from_slice(buf.as_slice())
        .map_err(|e| PlatformError::Serialization(format!("probe json decode failed: {e}")))?;

    Ok(PasteboardProbeResult {
        before_change_count: raw.before_change_count,
        after_change_count: raw.after_change_count,
        torn_read: raw.torn_read,
        probe: ClipboardProbe {
            platform: Some(PlatformKind::MacOs),
            advertised_formats: raw.advertised_formats,
            win_can_include_in_history: None,
            android_is_sensitive: false,
            source_app_id: raw.source_app_id,
            source_app_name: raw.source_app_name,
        },
    })
}

/// Reads a full multi-representation snapshot from `NSPasteboard.general` with
/// before/after `changeCount` torn-read verification.
pub fn read_pasteboard_snapshot() -> Result<PasteboardSnapshot, PlatformError> {
    let (status, buf) = ffi::call_swift_buf(|out_ptr, out_len| unsafe {
        ffi::unisync_macos_pb_read_snapshot(out_ptr, out_len)
    });
    if status != 0 {
        return Err(PlatformError::Pasteboard(format!(
            "read_snapshot failed (status {status}): {}",
            buf.to_string_lossy()
        )));
    }
    parse_snapshot_binary(buf.as_slice())
}

fn parse_snapshot_binary(data: &[u8]) -> Result<PasteboardSnapshot, PlatformError> {
    let raw = parse_raw_snapshot_frame(data)
        .map_err(|e| PlatformError::Serialization(e.to_string()))?;

    let advertised_formats: Vec<String> = match raw.types_json {
        Some(b) => serde_json::from_slice(&b).unwrap_or_default(),
        None => Vec::new(),
    };
    let file_paths: Vec<PathBuf> = match raw.files_json {
        Some(b) => serde_json::from_slice::<Vec<String>>(&b)
            .unwrap_or_default()
            .into_iter()
            .map(PathBuf::from)
            .collect(),
        None => Vec::new(),
    };

    let image = match (raw.image_bytes, raw.image_mime) {
        (Some(bytes), Some(mime_type)) if !bytes.is_empty() => Some(CapturedImage {
            bytes,
            mime_type,
            width: raw.image_width,
            height: raw.image_height,
        }),
        _ => None,
    };

    Ok(PasteboardSnapshot {
        before_change_count: raw.before_change_count,
        after_change_count: raw.after_change_count,
        torn_read: raw.torn_read,
        probe: ClipboardProbe {
            platform: Some(PlatformKind::MacOs),
            advertised_formats,
            win_can_include_in_history: None,
            android_is_sensitive: false,
            source_app_id: raw.source_app_id,
            source_app_name: raw.source_app_name,
        },
        plain_text: raw.plain_text,
        html: raw.html,
        rtf: raw.rtf,
        image,
        file_paths,
    })
}

/// Atomically writes text / HTML / RTF representations to `NSPasteboard.general`
/// tagged with the `com.unisync.origin` self-write marker.
pub fn write_text_with_origin(
    origin_tag: &str,
    plain: Option<&str>,
    html: Option<&str>,
    rtf: Option<&[u8]>,
) -> Result<i64, PlatformError> {
    let has_any = plain.is_some_and(|s| !s.is_empty())
        || html.is_some_and(|s| !s.is_empty())
        || rtf.is_some_and(|b| !b.is_empty());
    if !has_any {
        return Err(PlatformError::InvalidArgument(
            "text pasteboard write requires at least one non-empty representation".into(),
        ));
    }

    let origin = origin_tag.as_bytes();
    let (plain_ptr, plain_len) = match plain {
        Some(s) if !s.is_empty() => (s.as_ptr(), s.len()),
        _ => (std::ptr::null(), 0),
    };
    let (html_ptr, html_len) = match html {
        Some(s) if !s.is_empty() => (s.as_ptr(), s.len()),
        _ => (std::ptr::null(), 0),
    };
    let (rtf_ptr, rtf_len) = match rtf {
        Some(b) if !b.is_empty() => (b.as_ptr(), b.len()),
        _ => (std::ptr::null(), 0),
    };

    let change_count = unsafe {
        ffi::unisync_macos_pb_write_text(
            origin.as_ptr(),
            origin.len(),
            plain_ptr,
            plain_len,
            html_ptr,
            html_len,
            rtf_ptr,
            rtf_len,
        )
    };
    if change_count < 0 {
        return Err(PlatformError::Pasteboard(
            "failed to write text item to NSPasteboard".into(),
        ));
    }
    Ok(change_count)
}

/// Atomically writes raw image bytes (BMP/PNG/TIFF/JPEG) to `NSPasteboard.general`
/// tagged with the `com.unisync.origin` self-write marker.
///
/// Validates bytes & resolves the MIME-correct UTI BEFORE crossing FFI or clearing
/// the pasteboard, ensuring decode failures never destructively replace clipboard contents.
pub fn write_image_with_origin(
    origin_tag: &str,
    bytes: &[u8],
    mime_or_uti: &str,
) -> Result<i64, PlatformError> {
    let resolved = validate_and_resolve_image_write(bytes, mime_or_uti)
        .map_err(|msg| PlatformError::InvalidArgument(msg.into()))?;
    let uti = resolved.uti();
    let origin = origin_tag.as_bytes();
    let change_count = unsafe {
        ffi::unisync_macos_pb_write_image(
            origin.as_ptr(),
            origin.len(),
            bytes.as_ptr(),
            bytes.len(),
            uti.as_ptr(),
            uti.len(),
        )
    };
    if change_count < 0 {
        return Err(PlatformError::Pasteboard(
            "failed to decode or write image item to NSPasteboard".into(),
        ));
    }
    Ok(change_count)
}

// -----------------------------------------------------------------------------
// Lazy Remote File Provisioning Registry (`NSPasteboardItemDataProvider`)
// -----------------------------------------------------------------------------

struct LazyFileEntry {
    engine: Weak<UniSyncEngine>,
    runtime: tokio::runtime::Handle,
    item_id: Uuid,
    origin_device_id: DeviceId,
    relative_path: String,
    blob_hash: [u8; 32],
    expected_size: u64,
    staging_root: PathBuf,
    staged_path: Mutex<Option<PathBuf>>,
    passive_record: Option<PasteRecord>,
}

static NEXT_LAZY_TOKEN: AtomicU64 = AtomicU64::new(1);
static LAZY_FILE_REGISTRY: OnceLock<Mutex<HashMap<u64, Arc<LazyFileEntry>>>> = OnceLock::new();

fn lazy_registry() -> &'static Mutex<HashMap<u64, Arc<LazyFileEntry>>> {
    LAZY_FILE_REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Registration handle returned when lazy remote files are offered on `NSPasteboard`.
#[derive(Debug, Clone)]
pub struct LazyFileRegistration {
    pub change_count: i64,
    pub tokens: Vec<u64>,
}

/// Registers a lazy remote file offer on `NSPasteboard.general` using `NSPasteboardItemDataProvider`.
/// Zero bytes are pulled over the network until a target app requests `.fileURL` on `Cmd+V`.
pub fn register_lazy_remote_files(
    engine: &Arc<UniSyncEngine>,
    record: &PasteRecord,
    staging_root: PathBuf,
) -> Result<LazyFileRegistration, PlatformError> {
    register_lazy_remote_files_inner(engine, record, staging_root, false)
}

fn register_lazy_remote_files_inner(
    engine: &Arc<UniSyncEngine>,
    record: &PasteRecord,
    staging_root: PathBuf,
    is_passive_remote: bool,
) -> Result<LazyFileRegistration, PlatformError> {
    record
        .validate_file_paths()
        .map_err(PlatformError::InvalidArgument)?;
    engine.register_staging_root(&staging_root);

    let blob_ref = record
        .representations
        .iter()
        .find(|r| r.rep_type == PasteType::File)
        .and_then(|r| r.blob_ref.as_ref())
        .ok_or_else(|| {
            PlatformError::InvalidArgument("PasteRecord has no File BlobRef".into())
        })?;

    let entries: Vec<FileEntry> = if !blob_ref.file_manifest.is_empty() {
        blob_ref
            .file_manifest
            .iter()
            .filter(|e| !e.is_dir)
            .cloned()
            .collect()
    } else {
        let name = blob_ref
            .file_name
            .clone()
            .unwrap_or_else(|| format!("unisync-{}.bin", record.id));
        validate_relative_path(&name).map_err(PlatformError::InvalidArgument)?;
        vec![FileEntry {
            relative_path: name,
            size_bytes: blob_ref.total_size_bytes,
            blake3: blob_ref.blob_hash,
            is_dir: false,
            unix_mode: None,
        }]
    };

    if entries.is_empty() {
        return Err(PlatformError::InvalidArgument(
            "File BlobRef contains no regular files".into(),
        ));
    }

    let handle = tokio::runtime::Handle::try_current().map_err(|_| {
        PlatformError::Pasteboard(
            "register_lazy_remote_files must be called inside a Tokio runtime".into(),
        )
    })?;

    let mut tokens = Vec::with_capacity(entries.len());
    {
        let mut reg = lazy_registry().lock().expect("lazy registry lock");
        for file in entries {
            let token = NEXT_LAZY_TOKEN.fetch_add(1, Ordering::Relaxed);
            reg.insert(
                token,
                Arc::new(LazyFileEntry {
                    engine: Arc::downgrade(engine),
                    runtime: handle.clone(),
                    item_id: record.id,
                    origin_device_id: record.origin_device_id,
                    relative_path: file.relative_path,
                    blob_hash: file.blake3,
                    expected_size: file.size_bytes,
                    staging_root: staging_root.clone(),
                    staged_path: Mutex::new(None),
                    passive_record: is_passive_remote.then(|| record.clone()),
                }),
            );
            tokens.push(token);
        }
    }

    let origin_str = record.id.to_string();
    let change_count = unsafe {
        ffi::unisync_macos_pb_write_lazy_files(
            origin_str.as_ptr(),
            origin_str.len(),
            tokens.as_ptr(),
            tokens.len(),
            lazy_file_provide_trampoline,
            lazy_file_free_path_trampoline,
            lazy_file_release_trampoline,
        )
    };

    if change_count < 0 {
        let mut reg = lazy_registry().lock().expect("lazy registry lock");
        for t in &tokens {
            reg.remove(t);
        }
        return Err(PlatformError::Pasteboard(
            "failed to register lazy file providers on NSPasteboard".into(),
        ));
    }

    debug!(
        item_id = %record.id,
        file_count = tokens.len(),
        "registered lazy remote file promises on NSPasteboard"
    );
    Ok(LazyFileRegistration {
        change_count,
        tokens,
    })
}

/// Directly triggers the Swift `NSPasteboardItemDataProvider` fulfillment callback for a
/// registered lazy token and returns the resulting `file://` URL string.
pub fn fulfill_lazy_file_token(token: u64) -> Result<String, PlatformError> {
    let (status, buf) = ffi::call_swift_buf(|out_ptr, out_len| unsafe {
        ffi::unisync_macos_pb_fulfill_lazy_token(token, out_ptr, out_len)
    });
    if status == 0 {
        Ok(buf.to_string_lossy())
    } else {
        Err(PlatformError::Pasteboard(format!(
            "lazy file fulfillment failed (status {status}): {}",
            buf.to_string_lossy()
        )))
    }
}

fn pull_and_stage_lazy_entry(entry: &LazyFileEntry) -> Result<PathBuf, PlatformError> {
    if let Some(ref record) = entry.passive_record {
        let engine = entry.engine.upgrade().ok_or_else(|| {
            PlatformError::Pasteboard("UniSyncEngine has been shut down".into())
        })?;
        if !evaluate_engine_remote_policy(&engine, record).should_apply() {
            return Err(PlatformError::Pasteboard(
                "current macOS clipboard download policy forbids auto-pulling this file".into(),
            ));
        }
    }
    if let Some(existing) = entry.staged_path.lock().expect("staged lock").as_ref() {
        if existing.exists() {
            return Ok(existing.clone());
        }
    }

    validate_relative_path(&entry.relative_path).map_err(PlatformError::InvalidArgument)?;

    let engine = entry.engine.upgrade().ok_or_else(|| {
        PlatformError::Pasteboard("UniSyncEngine has been shut down".into())
    })?;
    let engine_for_note = engine.clone();

    let item_id = entry.item_id;
    let blob_hash = entry.blob_hash;
    let expected_size = entry.expected_size;
    let preferred_peer = Some(entry.origin_device_id);
    let runtime = entry.runtime.clone();

    let dest = entry
        .staging_root
        .join(entry.item_id.to_string())
        .join(&entry.relative_path);
    let dest_clone = dest.clone();

    // Safely bridge sync NSPasteboardItemDataProvider callback into Tokio without panicking,
    // streaming directly to disk in constant RAM so arbitrarily large files never OOM.
    if tokio::runtime::Handle::try_current().is_ok() {
        let eng = engine.clone();
        std::thread::spawn(move || {
            runtime.block_on(async move {
                eng.pull_remote_blob_to_path(
                    item_id,
                    blob_hash,
                    expected_size,
                    preferred_peer,
                    dest_clone,
                )
                .await
            })
        })
        .join()
        .map_err(|_| PlatformError::Pasteboard("lazy blob pull thread panicked".into()))??;
    } else {
        runtime.block_on(async move {
            engine
                .pull_remote_blob_to_path(
                    item_id,
                    blob_hash,
                    expected_size,
                    preferred_peer,
                    dest_clone,
                )
                .await
        })?;
    }

    *entry.staged_path.lock().expect("staged lock") = Some(dest.clone());
    engine_for_note.note_staged_remote_path(&dest);
    info!(
        item_id = %entry.item_id,
        path = %dest.display(),
        bytes = expected_size,
        "lazily pulled and staged verified remote file"
    );
    Ok(dest)
}

extern "C" fn lazy_file_provide_trampoline(
    token: u64,
    out_path_ptr: *mut *mut u8,
    out_path_len: *mut usize,
) -> i32 {
    let result = std::panic::catch_unwind(|| {
        if out_path_ptr.is_null() || out_path_len.is_null() {
            return -1;
        }
        let entry = {
            let reg = lazy_registry().lock().expect("lazy registry lock");
            reg.get(&token).cloned()
        };
        let Some(entry) = entry else {
            warn!(token, "lazy file token missing from registry");
            return -2;
        };

        match pull_and_stage_lazy_entry(&entry) {
            Ok(path) => {
                let path_str = path.to_string_lossy().into_owned();
                let mut boxed: Box<[u8]> = path_str.into_bytes().into_boxed_slice();
                let len = boxed.len();
                let ptr = boxed.as_mut_ptr();
                std::mem::forget(boxed);
                unsafe {
                    *out_path_ptr = ptr;
                    *out_path_len = len;
                }
                0
            }
            Err(err) => {
                warn!(token, error = %err, "lazy remote file pull failed");
                -3
            }
        }
    });

    result.unwrap_or(-99)
}

extern "C" fn lazy_file_free_path_trampoline(path_ptr: *mut u8, path_len: usize) {
    if !path_ptr.is_null() {
        let _ = std::panic::catch_unwind(|| unsafe {
            let slice_ptr = std::ptr::slice_from_raw_parts_mut(path_ptr, path_len);
            let _ = Box::from_raw(slice_ptr);
        });
    }
}

extern "C" fn lazy_file_release_trampoline(token: u64) {
    let _ = std::panic::catch_unwind(|| {
        if let Ok(mut reg) = lazy_registry().lock() {
            reg.remove(&token);
        }
    });
}

// -----------------------------------------------------------------------------
// High-Level PasteRecord -> NSPasteboard Writer
// -----------------------------------------------------------------------------

/// Writes a `PasteRecord` (text/HTML/RTF/URL/Color, image, or lazy remote file)
/// onto `NSPasteboard.general` with the `com.unisync.origin` self-write marker.
pub async fn write_record_to_pasteboard(
    engine: &Arc<UniSyncEngine>,
    record: &PasteRecord,
) -> Result<i64, PlatformError> {
    write_record_to_pasteboard_with_staging(engine, record, default_staging_root()).await
}

/// Same as [`write_record_to_pasteboard`] with an explicit staging directory (useful for tests).
pub async fn write_record_to_pasteboard_with_staging(
    engine: &Arc<UniSyncEngine>,
    record: &PasteRecord,
    staging_root: PathBuf,
) -> Result<i64, PlatformError> {
    let origin_tag = record.id.to_string();

    let change_count = match record.primary_type {
        PasteType::File => {
            Ok(register_lazy_remote_files(engine, record, staging_root)?.change_count)
        }
        PasteType::Image => {
            let img_rep = record
                .representations
                .iter()
                .find(|r| r.rep_type == PasteType::Image)
                .ok_or_else(|| {
                    PlatformError::InvalidArgument("image record missing image representation".into())
                })?;

            let bytes = if let Some(inline) = &img_rep.inline_data {
                inline.clone()
            } else if let Some(bref) = &img_rep.blob_ref {
                engine
                    .pull_remote_blob(
                        record.id,
                        bref.blob_hash,
                        bref.total_size_bytes,
                        Some(record.origin_device_id),
                    )
                    .await?
            } else {
                return Err(PlatformError::InvalidArgument(
                    "image representation has neither inline_data nor blob_ref".into(),
                ));
            };

            write_image_with_origin(&origin_tag, &bytes, &img_rep.mime_type)
        }
        PasteType::Text | PasteType::Url | PasteType::Html | PasteType::Rtf | PasteType::Color => {
            let mut plain: Option<String> = None;
            let mut html: Option<String> = None;
            let mut rtf: Option<Vec<u8>> = None;

            for rep in &record.representations {
                let Some(bytes) = &rep.inline_data else {
                    continue;
                };
                match rep.rep_type {
                    PasteType::Text | PasteType::Url | PasteType::Color if plain.is_none() => {
                        plain = String::from_utf8(bytes.clone()).ok();
                    }
                    PasteType::Html if html.is_none() => {
                        html = String::from_utf8(bytes.clone()).ok();
                    }
                    PasteType::Rtf if rtf.is_none() => {
                        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
                        if end > 0 {
                            rtf = Some(bytes[..end].to_vec());
                        }
                    }
                    _ => {}
                }
            }

            if plain.is_none() && html.is_none() && rtf.is_none() {
                plain = record.plain_text_preview();
            }

            write_text_with_origin(
                &origin_tag,
                plain.as_deref(),
                html.as_deref(),
                rtf.as_deref(),
            )
        }
    }?;

    engine.note_clipboard_materialized(record, false);
    Ok(change_count)
}

// -----------------------------------------------------------------------------
// MacosClipboardService (200 ms Poller + Remote Incoming Sync Listener)
// -----------------------------------------------------------------------------

/// Background macOS clipboard service bridging `NSPasteboard.general` and [`UniSyncEngine`].
///
/// - Polls `NSPasteboard.general.changeCount` every 200 ms with before/after `changeCount`
///   torn-read verification.
/// - Checks `com.unisync.origin`, password-manager concealment types, and Apple Universal
///   Clipboard types before reading payload bytes.
/// - Captures multi-representation text/HTML/RTF, raw HiDPI images, and local file URLs.
/// - Subscribes to `engine.subscribe()` so incoming `EngineEvent::RemotePasteReceived`
///   automatically writes to `NSPasteboard.general` tagged with `com.unisync.origin`.
pub struct MacosClipboardService {
    engine: Arc<UniSyncEngine>,
    automatic_sync: Arc<AutomaticClipboardSync>,
    staging_root: PathBuf,
    poller_state: Arc<Mutex<MacosPollerState>>,
    shutdown_tx: watch::Sender<bool>,
    poller_task: Option<JoinHandle<()>>,
    remote_task: Option<JoinHandle<()>>,
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn seed_latest_local_hlc(engine: &UniSyncEngine, poller: &mut MacosPollerState) {
    let self_id = engine.device_id();
    let filter = SearchFilter {
        limit: 25,
        ..Default::default()
    };
    if let Ok(items) = engine.search(&filter) {
        for rec in items {
            if rec.origin_device_id == self_id {
                poller.record_local_hlc(rec.updated_hlc);
                break;
            }
        }
    }
}

fn evaluate_engine_remote_policy(
    engine: &UniSyncEngine,
    record: &PasteRecord,
) -> RemotePastePolicyDecision {
    if is_attachment_record(record) {
        if engine.can_auto_download_clipboard(record) {
            RemotePastePolicyDecision::ApplyToClipboard
        } else {
            let reason = match engine.clipboard_download_policy().effective.mode {
                ClipboardDownloadMode::Off => "policy_off",
                ClipboardDownloadMode::TextOnly => "policy_text_only_forbids_attachments",
                ClipboardDownloadMode::SizeLimit => "policy_attachment_exceeds_size_limit",
            };
            RemotePastePolicyDecision::HistoryOnly { reason }
        }
    } else if engine.clipboard_download_policy().effective.allows_text() {
        RemotePastePolicyDecision::ApplyToClipboard
    } else {
        RemotePastePolicyDecision::HistoryOnly {
            reason: "policy_off",
        }
    }
}

impl MacosClipboardService {
    /// Starts the 200 ms macOS `NSPasteboard` monitor and remote paste applier, enforcing
    /// the engine's live receiving-device clipboard download policy and local revision guards.
    pub fn start(engine: Arc<UniSyncEngine>) -> Result<Self, PlatformError> {
        Self::start_with_staging_root(engine, default_staging_root())
    }

    pub fn start_with_automatic_sync(
        engine: Arc<UniSyncEngine>,
        enabled: bool,
    ) -> Result<Self, PlatformError> {
        Self::start_service(engine, default_staging_root(), enabled)
    }

    /// Starts the clipboard service with an explicit staging directory for lazy remote files.
    pub fn start_with_staging_root(
        engine: Arc<UniSyncEngine>,
        staging_root: PathBuf,
    ) -> Result<Self, PlatformError> {
        Self::start_service(engine, staging_root, true)
    }

    fn start_service(
        engine: Arc<UniSyncEngine>,
        staging_root: PathBuf,
        enabled: bool,
    ) -> Result<Self, PlatformError> {
        engine.register_staging_root(&staging_root);
        let (shutdown_tx, shutdown_rx_poll) = watch::channel(false);
        let shutdown_rx_remote = shutdown_tx.subscribe();
        let automatic_sync = Arc::new(AutomaticClipboardSync::new(engine.clone(), enabled));

        let initial_change_count = if enabled { current_change_count() } else { -1 };
        let mut initial_poller =
            MacosPollerState::new(initial_change_count, DEFAULT_MAX_SAME_REV_RETRIES);
        seed_latest_local_hlc(&engine, &mut initial_poller);
        let poller_state = Arc::new(Mutex::new(initial_poller));

        let poll_engine = engine.clone();
        let poll_state = poller_state.clone();
        let poll_sync = automatic_sync.clone();
        let poller_task = tokio::spawn(async move {
            run_pasteboard_poller(poll_engine, poll_state, poll_sync, shutdown_rx_poll).await;
        });

        let remote_engine = engine.clone();
        let remote_staging = staging_root.clone();
        let remote_poller = poller_state.clone();
        let events = automatic_sync.events();
        let remote_task = tokio::spawn(async move {
            run_remote_paste_applier(
                remote_engine,
                remote_staging,
                remote_poller,
                events,
                shutdown_rx_remote,
            )
            .await;
        });

        info!("MacosClipboardService started (200 ms changeCount poller + remote applier)");
        Ok(Self {
            engine,
            automatic_sync,
            staging_root,
            poller_state,
            shutdown_tx,
            poller_task: Some(poller_task),
            remote_task: Some(remote_task),
        })
    }

    pub fn set_automatic_sync(&self, enabled: bool) {
        self.automatic_sync.set_enabled(enabled, || {
            let mut poller = self.poller_state.lock().expect("poller state lock");
            let count = current_change_count();
            if poller.should_poll(count) {
                poller.record_ignored_local(count, now_unix_ms());
            }
            seed_latest_local_hlc(&self.engine, &mut poller);
        });
    }

    /// Explicit manual clipboard write (e.g., desktop Copy / Auto-paste). Always permitted
    /// regardless of automatic download policy and updates `poller_state` self-write tracking.
    pub async fn write_record_and_wait(
        &self,
        record: &PasteRecord,
        plain_text_only: bool,
    ) -> Result<i64, PlatformError> {
        let change_count = if plain_text_only {
            let plain = record.plain_text_preview().ok_or_else(|| {
                PlatformError::InvalidArgument("No plain text is available".into())
            })?;
            let cc = write_text_with_origin(&record.id.to_string(), Some(&plain), None, None)?;
            self.engine.note_clipboard_materialized(record, true);
            cc
        } else {
            write_record_to_pasteboard_with_staging(
                &self.engine,
                record,
                self.staging_root.clone(),
            )
            .await?
        };
        self.poller_state
            .lock()
            .expect("poller state lock")
            .record_self_write(change_count);
        Ok(change_count)
    }

    /// Gracefully stops both background tasks.
    pub async fn stop(mut self) {
        let _ = self.shutdown_tx.send(true);
        if let Some(h) = self.poller_task.take() {
            let _ = h.await;
        }
        if let Some(h) = self.remote_task.take() {
            let _ = h.await;
        }
    }
}

impl Drop for MacosClipboardService {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send(true);
        if let Some(h) = self.poller_task.take() {
            h.abort();
        }
        if let Some(h) = self.remote_task.take() {
            h.abort();
        }
    }
}

async fn run_pasteboard_poller(
    engine: Arc<UniSyncEngine>,
    poller_state: Arc<Mutex<MacosPollerState>>,
    automatic_sync: Arc<AutomaticClipboardSync>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let mut interval = tokio::time::interval(POLL_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    break;
                }
            }
            _ = interval.tick() => {
                let Some(session) = automatic_sync.session() else { continue };
                let Some(count) = session.commit(current_change_count) else { continue };
                if !poller_state.lock().expect("poller state lock").should_poll(count) {
                    continue;
                }

                // Step 1: Probe metadata ONLY with torn-read verification before touching payload bytes.
                // Do NOT advance committed_change_count until Step 2 finishes or policy ignores!
                let Some(probe_res) = session.while_active(probe_with_torn_read_retry()).await else {
                    continue;
                };
                let Some(probe_res) = probe_res else {
                    let Some(retry) = session.commit(|| {
                        poller_state.lock().expect("poller state lock").record_transient_failure(count)
                    }) else { continue };
                    match retry {
                        MacosRetryDisposition::RetrySameRevision { change_count, attempt } => {
                            debug!(
                                change_count,
                                attempt,
                                "pasteboard probe failed transiently; will retry same revision"
                            );
                        }
                        MacosRetryDisposition::GiveUpRevision { change_count } => {
                            warn!(
                                change_count,
                                "exhausted macOS same-revision probe retries"
                            );
                        }
                    }
                    continue;
                };

                // Block self-origin and password-manager/concealed pasteboards BEFORE reading bytes!
                let pre_decision = evaluate_capture_policy(
                    &probe_res.probe,
                    &PrivacyPolicyConfig::default_enabled(),
                );
                if let CaptureDecision::Ignore { reason } = pre_decision {
                    session.commit(|| {
                        let mut st = poller_state.lock().expect("poller state lock");
                        if reason == "self_origin_marker" {
                            st.record_ignored(probe_res.after_change_count);
                        } else {
                            st.record_ignored_local(probe_res.after_change_count, now_unix_ms());
                        }
                    });
                    debug!(reason, change_count = probe_res.after_change_count, "ignoring pasteboard change");
                    continue;
                }

                if !advertised_has_capturable_payload(&probe_res.probe.advertised_formats) {
                    session.commit(|| {
                        poller_state.lock().expect("poller state lock").record_ignored(probe_res.after_change_count);
                    });
                    continue;
                }

                // Step 2: Read full multi-representation snapshot with torn-read verification.
                let Some(snapshot) = session.while_active(read_snapshot_with_torn_read_retry()).await else {
                    continue;
                };
                let Some(snapshot) = snapshot else {
                    let Some(retry) = session.commit(|| {
                        poller_state.lock().expect("poller state lock").record_transient_failure(probe_res.after_change_count)
                    }) else { continue };
                    match retry {
                        MacosRetryDisposition::RetrySameRevision { change_count, attempt } => {
                            debug!(
                                change_count,
                                attempt,
                                "pasteboard snapshot read failed transiently; will retry same revision"
                            );
                        }
                        MacosRetryDisposition::GiveUpRevision { change_count } => {
                            warn!(
                                change_count,
                                "exhausted macOS same-revision snapshot retries"
                            );
                        }
                    }
                    continue;
                };

                // Re-verify policy in case changeCount moved between probe and snapshot
                let post_decision = evaluate_capture_policy(
                    &snapshot.probe,
                    &PrivacyPolicyConfig::default_enabled(),
                );
                if let CaptureDecision::Ignore { reason } = post_decision {
                    session.commit(|| {
                        let mut st = poller_state.lock().expect("poller state lock");
                        if reason == "self_origin_marker" {
                            st.record_ignored(snapshot.after_change_count);
                        } else {
                            st.record_ignored_local(snapshot.after_change_count, now_unix_ms());
                        }
                    });
                    debug!(reason, change_count = snapshot.after_change_count, "ignoring pasteboard snapshot");
                    continue;
                }

                let snap_cc = snapshot.after_change_count;
                let has_raw_files = !snapshot.file_paths.is_empty();
                let existing_paths = normalize_existing_macos_paths(snapshot.file_paths.clone());
                let disposition = resolve_macos_snapshot_disposition(
                    &snapshot.probe.advertised_formats,
                    has_raw_files,
                    !existing_paths.is_empty(),
                    snapshot.image.as_ref().map(|i| i.mime_type.as_str()),
                    snapshot.plain_text.as_deref(),
                    snapshot.html.as_deref(),
                    snapshot.rtf.is_some(),
                );
                match disposition {
                    MacosSnapshotDisposition::Capture(selection) => {
                        if !session.is_active() {
                            continue;
                        }
                        let dispatched = dispatch_snapshot_to_engine(
                            &engine,
                            snapshot,
                            existing_paths,
                            selection,
                        )
                        .await;
                        session.commit(|| {
                            let mut poller = poller_state.lock().expect("poller state lock");
                            match dispatched {
                                Some(Some(captured)) => {
                                    poller.record_local_capture(snap_cc, captured.updated_hlc);
                                }
                                Some(None) => poller.record_captured(snap_cc),
                                None => {
                                    poller.record_transient_failure(snap_cc);
                                }
                            }
                        });
                    }
                    MacosSnapshotDisposition::IgnoreEmpty => {
                        session.commit(|| {
                            poller_state.lock().expect("poller state lock").record_ignored(snap_cc);
                        });
                    }
                    MacosSnapshotDisposition::RetryPromisedPayload => {
                        let Some(retry) = session.commit(|| {
                            poller_state.lock().expect("poller state lock").record_transient_failure(snap_cc)
                        }) else { continue };
                        match retry {
                            MacosRetryDisposition::RetrySameRevision { change_count, attempt } => {
                                debug!(
                                    change_count,
                                    attempt,
                                    "pasteboard advertised capturable/file formats but payload not ready; retrying same revision"
                                );
                            }
                            MacosRetryDisposition::GiveUpRevision { change_count } => {
                                warn!(
                                    change_count,
                                    "exhausted macOS same-revision retries on empty promised payload"
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}

async fn probe_with_torn_read_retry() -> Option<PasteboardProbeResult> {
    for attempt in 0..=MAX_TORN_READ_RETRIES {
        match probe_pasteboard() {
            Ok(res) if !res.torn_read => return Some(res),
            Ok(res) => {
                debug!(
                    attempt,
                    before = res.before_change_count,
                    after = res.after_change_count,
                    "pasteboard probe torn read detected; retrying"
                );
                tokio::time::sleep(TORN_READ_RETRY_DELAY).await;
            }
            Err(err) => {
                debug!(attempt, error = %err, "pasteboard probe error; retrying");
                tokio::time::sleep(TORN_READ_RETRY_DELAY).await;
            }
        }
    }
    None
}

async fn read_snapshot_with_torn_read_retry() -> Option<PasteboardSnapshot> {
    for attempt in 0..=MAX_TORN_READ_RETRIES {
        match read_pasteboard_snapshot() {
            Ok(snap) if !snap.torn_read => return Some(snap),
            Ok(snap) => {
                debug!(
                    attempt,
                    before = snap.before_change_count,
                    after = snap.after_change_count,
                    "pasteboard snapshot torn read detected; retrying"
                );
                tokio::time::sleep(TORN_READ_RETRY_DELAY).await;
            }
            Err(err) => {
                debug!(attempt, error = %err, "pasteboard snapshot read error; retrying");
                tokio::time::sleep(TORN_READ_RETRY_DELAY).await;
            }
        }
    }
    None
}

async fn dispatch_snapshot_to_engine(
    engine: &Arc<UniSyncEngine>,
    snapshot: PasteboardSnapshot,
    existing_paths: Vec<PathBuf>,
    selection: MacosCaptureSelection,
) -> Option<Option<PasteRecord>> {
    match selection {
        MacosCaptureSelection::Files => match engine
            .capture_local_files(existing_paths, &snapshot.probe)
            .await
        {
            Ok(rec) => Some(rec),
            Err(err) => {
                warn!(error = %err, "failed to capture local files/folders");
                Some(None)
            }
        },
        MacosCaptureSelection::Image => {
            if let Some(img) = snapshot.image {
                match engine
                    .capture_local_image(
                        img.bytes,
                        img.mime_type,
                        img.width,
                        img.height,
                        None,
                        &snapshot.probe,
                    )
                    .await
                {
                    Ok(rec) => Some(rec),
                    Err(err) => {
                        warn!(error = %err, "failed to capture local image");
                        Some(None)
                    }
                }
            } else {
                None
            }
        }
        MacosCaptureSelection::RichText => {
            let plain = snapshot.plain_text.unwrap_or_default();
            match engine
                .capture_local_text(plain, snapshot.html, snapshot.rtf, &snapshot.probe)
                .await
            {
                Ok(rec) => Some(rec),
                Err(err) => {
                    warn!(error = %err, "failed to capture local text");
                    Some(None)
                }
            }
        }
        MacosCaptureSelection::Empty => None,
    }
}

enum PreparedMacosRemoteWrite {
    File,
    Image {
        bytes: Vec<u8>,
        mime_type: String,
    },
    Text {
        plain: Option<String>,
        html: Option<String>,
        rtf: Option<Vec<u8>>,
    },
}

async fn prepare_passive_macos_remote_write(
    engine: &Arc<UniSyncEngine>,
    record: &PasteRecord,
) -> Result<PreparedMacosRemoteWrite, PlatformError> {
    match record.primary_type {
        PasteType::File => {
            record
                .validate_file_paths()
                .map_err(PlatformError::InvalidArgument)?;
            Ok(PreparedMacosRemoteWrite::File)
        }
        PasteType::Image => {
            let img_rep = record
                .representations
                .iter()
                .find(|r| r.rep_type == PasteType::Image)
                .ok_or_else(|| {
                    PlatformError::InvalidArgument(
                        "image record missing image representation".into(),
                    )
                })?;

            let bytes = if let Some(inline) = &img_rep.inline_data {
                inline.clone()
            } else if let Some(bref) = &img_rep.blob_ref {
                engine
                    .pull_remote_blob(
                        record.id,
                        bref.blob_hash,
                        bref.total_size_bytes,
                        Some(record.origin_device_id),
                    )
                    .await?
            } else {
                return Err(PlatformError::InvalidArgument(
                    "image representation has neither inline_data nor blob_ref".into(),
                ));
            };

            validate_and_resolve_image_write(&bytes, &img_rep.mime_type)
                .map_err(|msg| PlatformError::InvalidArgument(msg.into()))?;
            Ok(PreparedMacosRemoteWrite::Image {
                bytes,
                mime_type: img_rep.mime_type.clone(),
            })
        }
        PasteType::Text | PasteType::Url | PasteType::Html | PasteType::Rtf | PasteType::Color => {
            let mut plain: Option<String> = None;
            let mut html: Option<String> = None;
            let mut rtf: Option<Vec<u8>> = None;

            for rep in &record.representations {
                let Some(bytes) = &rep.inline_data else {
                    continue;
                };
                match rep.rep_type {
                    PasteType::Text | PasteType::Url | PasteType::Color if plain.is_none() => {
                        plain = String::from_utf8(bytes.clone()).ok();
                    }
                    PasteType::Html if html.is_none() => {
                        html = String::from_utf8(bytes.clone()).ok();
                    }
                    PasteType::Rtf if rtf.is_none() => {
                        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
                        if end > 0 {
                            rtf = Some(bytes[..end].to_vec());
                        }
                    }
                    _ => {}
                }
            }

            if plain.is_none() && html.is_none() && rtf.is_none() {
                plain = record.plain_text_preview();
            }

            Ok(PreparedMacosRemoteWrite::Text { plain, html, rtf })
        }
    }
}

async fn run_remote_paste_applier(
    engine: Arc<UniSyncEngine>,
    staging_root: PathBuf,
    poller_state: Arc<Mutex<MacosPollerState>>,
    mut events: ClipboardSyncEvents,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    loop {
        tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    break;
                }
            }
            ev = events.recv() => {
                let Some((event, session)) = ev else { break };
                match event {
                    EngineEvent::LocalPasteCaptured(local_rec) => {
                        poller_state
                            .lock()
                            .expect("poller state lock")
                            .record_local_hlc(local_rec.updated_hlc);
                    }
                    EngineEvent::RemotePasteReceived(record) => {
                        // 1. Local pasteboard sequence/revision check FIRST (before collecting
                        //    text or pulling any remote image/file bytes).
                        let Some(baseline_cc) = session.commit(current_change_count) else { continue };
                        if let Err(reason) = poller_state
                            .lock()
                            .expect("poller state lock")
                            .can_accept_remote_paste(baseline_cc, record.created_hlc)
                        {
                            debug!(
                                item_id = %record.id,
                                reason,
                                "skipped automatic macOS remote paste due to newer local clipboard revision"
                            );
                            continue;
                        }

                        // 2. Receiving-device policy check BEFORE pulling any remote image or
                        //    registering lazy file promises.
                        if let RemotePastePolicyDecision::HistoryOnly { reason } =
                            evaluate_engine_remote_policy(&engine, &record)
                        {
                            debug!(
                                item_id = %record.id,
                                primary_type = ?record.primary_type,
                                reason,
                                "kept remote clipboard item in history only under current macOS policy"
                            );
                            continue;
                        }

                        let Some(prepared) = session
                            .while_active(prepare_passive_macos_remote_write(&engine, &record))
                            .await else { continue };
                        let prepared = match prepared {
                            Ok(prepared) => prepared,
                            Err(err) => {
                                warn!(
                                    item_id = %record.id,
                                    error = %err,
                                    "failed to prepare remote paste for NSPasteboard"
                                );
                                continue;
                            }
                        };

                        session.commit(|| {
                            // 3. Final guard right BEFORE destructive NSPasteboard.clearContents() write.
                            if !evaluate_engine_remote_policy(&engine, &record).should_apply() {
                                debug!(
                                    item_id = %record.id,
                                    "aborted macOS remote paste before write after policy changed"
                                );
                                return;
                            }
                            let current_cc = current_change_count();
                            if let Err(reason) = poller_state
                                .lock()
                                .expect("poller state lock")
                                .can_commit_remote_paste(baseline_cc, current_cc, record.created_hlc)
                            {
                                debug!(
                                    item_id = %record.id,
                                    reason,
                                    "aborted macOS remote paste before write due to newer local clipboard revision"
                                );
                                return;
                            }

                            let origin_tag = record.id.to_string();
                            let write_res = match prepared {
                                PreparedMacosRemoteWrite::File => register_lazy_remote_files_inner(
                                    &engine,
                                    &record,
                                    staging_root.clone(),
                                    true,
                                )
                                .map(|reg| reg.change_count),
                                PreparedMacosRemoteWrite::Image { bytes, mime_type } => {
                                    write_image_with_origin(&origin_tag, &bytes, &mime_type)
                                }
                                PreparedMacosRemoteWrite::Text { plain, html, rtf } => {
                                    write_text_with_origin(
                                        &origin_tag,
                                        plain.as_deref(),
                                        html.as_deref(),
                                        rtf.as_deref(),
                                    )
                                }
                            };

                            match write_res {
                                Ok(change_count) => {
                                    engine.note_clipboard_materialized(&record, false);
                                    poller_state
                                        .lock()
                                        .expect("poller state lock")
                                        .record_remote_applied(change_count, record.created_hlc);
                                }
                                Err(err) => {
                                    warn!(
                                        item_id = %record.id,
                                        error = %err,
                                        "failed to apply remote paste to NSPasteboard"
                                    );
                                }
                            }
                        });
                    }
                    _ => {}
                }
            }
        }
    }
}

/// RAII guard that backs up `NSPasteboard.general` and restores it when dropped.
/// Useful for polite test cleanup so tests never clobber the user's clipboard.
pub struct PasteboardBackupGuard {
    handle: *mut c_void,
}

unsafe impl Send for PasteboardBackupGuard {}

impl PasteboardBackupGuard {
    pub fn capture() -> Self {
        let handle = unsafe { ffi::unisync_macos_pb_backup() };
        Self { handle }
    }
}

impl Drop for PasteboardBackupGuard {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                ffi::unisync_macos_pb_restore(self.handle);
            }
            self.handle = std::ptr::null_mut();
        }
    }
}

/// Helper to check whether a staging directory exists and clean old staging items if needed.
pub fn clean_staging_item(staging_root: &Path, item_id: Uuid) -> std::io::Result<()> {
    let dir = staging_root.join(item_id.to_string());
    if dir.exists() {
        fs::remove_dir_all(dir)?;
    }
    Ok(())
}
