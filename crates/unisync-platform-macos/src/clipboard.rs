use crate::activity::BackgroundActivityGuard;
use crate::clipboard_logic::{
    advertised_has_capturable_payload, group_manifest_by_top_level_roots, is_attachment_record,
    normalize_existing_macos_paths, normalize_otp_pasteboard_code, parse_raw_snapshot_frame,
    resolve_macos_snapshot_disposition, validate_and_resolve_image_write, AvailabilityOutcome,
    MacosCaptureSelection, MacosPollerState, MacosRetryDisposition, MacosSnapshotDisposition,
    PendingImageRetryState, RemotePastePolicyDecision, DEFAULT_MAX_SAME_REV_RETRIES,
};
use crate::ffi;
use crate::PlatformError;
use serde::Deserialize;
use std::collections::HashMap;
use std::ffi::c_void;
#[cfg(test)]
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, RwLock, RwLockReadGuard, RwLockWriteGuard, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};
use unisync_core::{
    evaluate_capture_policy, CaptureDecision, ClipboardDownloadMode, ClipboardProbe, EngineEvent,
    PrivacyPolicyConfig, SearchFilter, UniSyncEngine,
};
use unisync_desktop_clipboard::{AutomaticClipboardSync, ClipboardSyncEvents, ClipboardSyncSession};
use unisync_protocol::{
    validate_relative_path, HlcTimestamp, PasteRecord, PasteType, PlatformKind,
};
#[cfg(test)]
use unisync_protocol::DeviceId;
use uuid::Uuid;

fn lock_unpoisoned<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn read_unpoisoned<T>(rw: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    rw.read().unwrap_or_else(|e| e.into_inner())
}

fn write_unpoisoned<T>(rw: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    rw.write().unwrap_or_else(|e| e.into_inner())
}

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
    write_text_with_origin_and_url(origin_tag, plain, None, html, rtf)
}

/// Atomically writes text / URL (`public.url`) / HTML / RTF representations to `NSPasteboard.general`
/// tagged with the `com.unisync.origin` self-write marker.
pub fn write_text_with_origin_and_url(
    origin_tag: &str,
    plain: Option<&str>,
    url: Option<&str>,
    html: Option<&str>,
    rtf: Option<&[u8]>,
) -> Result<i64, PlatformError> {
    write_text_if_unchanged(origin_tag, plain, url, html, rtf, None)
}

fn write_text_if_unchanged(
    origin_tag: &str,
    plain: Option<&str>,
    url: Option<&str>,
    html: Option<&str>,
    rtf: Option<&[u8]>,
    expected_change_count: Option<i64>,
) -> Result<i64, PlatformError> {
    let has_any = plain.is_some_and(|s| !s.is_empty())
        || url.is_some_and(|s| !s.is_empty())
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
    let (url_ptr, url_len) = match url {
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
        ffi::unisync_macos_pb_write_text_if_unchanged(
            origin.as_ptr(),
            origin.len(),
            plain_ptr,
            plain_len,
            url_ptr,
            url_len,
            html_ptr,
            html_len,
            rtf_ptr,
            rtf_len,
            expected_change_count.unwrap_or(-1),
        )
    };
    if change_count == -2 {
        return Err(PlatformError::Pasteboard(
            "pasteboard changed while preparing the remote text".into(),
        ));
    }
    if change_count < 0 {
        return Err(PlatformError::Pasteboard(
            "failed to write text item to NSPasteboard".into(),
        ));
    }
    Ok(change_count)
}

/// Writes an ephemeral OTP verification code to `NSPasteboard.general` together with
/// `com.unisync.origin`, `org.nspasteboard.TransientType`, and
/// `org.nspasteboard.AutoGeneratedType` so `Cmd+V` works immediately while other clipboard
/// managers ignore the transient 2FA code and UniSync avoids echo loops.
pub fn write_otp_to_pasteboard(code: &str) -> Result<(), String> {
    write_tracked_otp(None, code)
}

static OTP_WRITE: std::sync::Mutex<Option<(Option<u128>, i64)>> = std::sync::Mutex::new(None);

pub fn write_otp_item_to_pasteboard(id: u128, code: &str) -> Result<(), String> {
    write_tracked_otp(Some(id), code)
}

fn write_tracked_otp(id: Option<u128>, code: &str) -> Result<(), String> {
    let revision = write_otp_to_pasteboard_with_origin("unisync-otp", code)?;
    *OTP_WRITE.lock().unwrap_or_else(|e| e.into_inner()) = Some((id, revision));
    Ok(())
}

fn write_otp_to_pasteboard_with_origin(origin_tag: &str, code: &str) -> Result<i64, String> {
    let trimmed = normalize_otp_pasteboard_code(code)?;
    let origin = origin_tag.as_bytes();
    let change_count = unsafe {
        ffi::unisync_macos_pb_write_otp(
            origin.as_ptr(),
            origin.len(),
            trimmed.as_ptr(),
            trimmed.len(),
        )
    };
    if change_count < 0 {
        return Err("failed to write ephemeral OTP to NSPasteboard".to_string());
    }
    Ok(change_count)
}

/// Clears `NSPasteboard.general` ONLY if its current plain-text content still matches `code`
/// (trimmed), so expired or burned OTPs vanish safely without overwriting anything the user
/// copied later. Returns `Ok(true)` when cleared and `Ok(false)` when left untouched.
pub fn clear_pasteboard_if_matches(code: &str) -> Result<bool, String> {
    clear_tracked_otp(None, code)
}

pub fn clear_otp_item_if_matches(id: u128, code: &str) -> Result<bool, String> {
    clear_tracked_otp(Some(id), code)
}

fn clear_tracked_otp(id: Option<u128>, code: &str) -> Result<bool, String> {
    let trimmed = code.trim();
    if trimmed.is_empty() {
        return Ok(false);
    }
    // Do not hold the lock across a dispatch to AppKit's main thread.
    let saved = *OTP_WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let Some((owner, revision)) = saved else {
        return Ok(false);
    };
    if owner != id {
        return Ok(false);
    }
    let status = unsafe {
        ffi::unisync_macos_pb_clear_if_matches(trimmed.as_ptr(), trimmed.len(), revision)
    };
    match status {
        1 => Ok(true),
        0 => Ok(false),
        other => Err(format!(
            "failed to verify/clear NSPasteboard for OTP (status {other})"
        )),
    }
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
    write_image_if_unchanged(origin_tag, bytes, mime_or_uti, None)
}

fn write_image_if_unchanged(
    origin_tag: &str,
    bytes: &[u8],
    mime_or_uti: &str,
    expected_change_count: Option<i64>,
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
            expected_change_count.unwrap_or(-1),
        )
    };
    if change_count == -2 {
        return Err(PlatformError::Pasteboard(
            "pasteboard changed while preparing the remote image".into(),
        ));
    }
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
    root_name: String,
    offer: Arc<LazyFileOffer>,
}

struct LazyFileOffer {
    engine: std::sync::Weak<UniSyncEngine>,
    runtime: tokio::runtime::Handle,
    record: PasteRecord,
    staging_root: PathBuf,
    session: Option<Arc<ClipboardSyncSession>>,
    change_count: std::sync::atomic::AtomicI64,
    status: watch::Sender<LazyFileStatus>,
}

#[derive(Clone)]
enum LazyFileStatus {
    Pending,
    Downloading,
    Ready(Arc<Vec<PathBuf>>),
    Failed(Arc<str>),
}

static LAZY_FILE_REGISTRY: OnceLock<Mutex<HashMap<u64, Arc<LazyFileEntry>>>> = OnceLock::new();

static NEXT_LAZY_TOKEN: AtomicU64 = AtomicU64::new(1);

fn lazy_registry() -> &'static Mutex<HashMap<u64, Arc<LazyFileEntry>>> {
    LAZY_FILE_REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Registration handle returned when lazy remote files are offered on `NSPasteboard`.
#[derive(Debug, Clone)]
pub struct LazyFileRegistration {
    pub change_count: i64,
    pub tokens: Vec<u64>,
}

/// Registers a lazy remote file/folder offer on `NSPasteboard.general` using
/// `NSPasteboardItemDataProvider`. Zero bytes are pulled over the network until a target app
/// requests `.fileURL` on `Cmd+V`. Preserves full directory hierarchies (including empty dirs).
pub fn register_lazy_remote_files(
    engine: &Arc<UniSyncEngine>,
    record: &PasteRecord,
    staging_root: PathBuf,
) -> Result<LazyFileRegistration, PlatformError> {
    register_lazy_remote_files_inner(engine, record, staging_root, None, None)
}

fn register_lazy_remote_files_inner(
    engine: &Arc<UniSyncEngine>,
    record: &PasteRecord,
    staging_root: PathBuf,
    session: Option<Arc<ClipboardSyncSession>>,
    expected_change_count: Option<i64>,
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

    let roots: Vec<String> = if !blob_ref.file_manifest.is_empty() {
        group_manifest_by_top_level_roots(&blob_ref.file_manifest)
            .map_err(PlatformError::InvalidArgument)?
            .into_iter()
            .map(|(name, _)| name)
            .collect()
    } else {
        let name = blob_ref
            .file_name
            .clone()
            .unwrap_or_else(|| format!("unisync-{}.bin", record.id));
        validate_relative_path(&name).map_err(PlatformError::InvalidArgument)?;
        vec![name]
    };
    if roots.is_empty() {
        return Err(PlatformError::InvalidArgument(
            "File BlobRef contains no files or directories".into(),
        ));
    }

    let runtime = tokio::runtime::Handle::try_current()
        .map_err(|_| PlatformError::Pasteboard("A Tokio runtime is required for file offers".into()))?;
    let offer = Arc::new(LazyFileOffer {
        engine: Arc::downgrade(engine),
        runtime,
        record: record.clone(),
        staging_root,
        session,
        change_count: std::sync::atomic::AtomicI64::new(-1),
        status: watch::channel(LazyFileStatus::Pending).0,
    });
    let mut tokens = Vec::with_capacity(roots.len());
    {
        let mut registry = lock_unpoisoned(lazy_registry());
        for root_name in roots {
            let token = NEXT_LAZY_TOKEN.fetch_add(1, Ordering::Relaxed);
            registry.insert(token, Arc::new(LazyFileEntry { root_name, offer: offer.clone() }));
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
            expected_change_count.unwrap_or(-1),
        )
    };

    offer.change_count.store(change_count, Ordering::Release);
    if change_count < 0 {
        let mut reg = lock_unpoisoned(lazy_registry());
        for t in &tokens {
            reg.remove(t);
        }
        return Err(PlatformError::Pasteboard(
            "failed to register lazy file providers on NSPasteboard".into(),
        ));
    }

    debug!(
        item_id = %record.id,
        root_count = tokens.len(),
        "registered lazy remote file/folder promises on NSPasteboard"
    );
    Ok(LazyFileRegistration {
        change_count,
        tokens,
    })
}

/// Directly triggers the Swift `NSPasteboardItemDataProvider` fulfillment callback for a
/// registered lazy token and returns the resulting `file://` URL string.
/// Fulfill a registered token from a test client without invoking Finder.
pub async fn fulfill_lazy_file_token(token: u64) -> Result<String, PlatformError> {
    let entry = lock_unpoisoned(lazy_registry())
        .get(&token)
        .cloned()
        .ok_or_else(|| PlatformError::Pasteboard("Unknown lazy file token".into()))?;
    let mut status = entry.offer.status.subscribe();
    start_lazy_file_staging(&entry.offer, false);
    let status = status
        .wait_for(|status| matches!(status, LazyFileStatus::Ready(_) | LazyFileStatus::Failed(_)))
        .await
        .map_err(|_| PlatformError::Pasteboard("File offer ended".into()))?;
    match &*status {
        LazyFileStatus::Ready(paths) => {
            let path = path_for_root(paths, &entry.root_name)
                .ok_or_else(|| PlatformError::Pasteboard("Staged file root is missing".into()))?;
            url::Url::from_file_path(path)
                .map(|url| url.to_string())
                .map_err(|_| PlatformError::Pasteboard("Invalid staged file URL".into()))
        }
        LazyFileStatus::Failed(error) => Err(PlatformError::Pasteboard(error.to_string())),
        LazyFileStatus::Pending | LazyFileStatus::Downloading => unreachable!(),
    }
}

fn path_for_root<'a>(paths: &'a [PathBuf], root: &str) -> Option<&'a Path> {
    paths.iter().find(|path| path.file_name() == Some(std::ffi::OsStr::new(root))).map(PathBuf::as_path)
}

fn start_lazy_file_staging(offer: &Arc<LazyFileOffer>, publish: bool) {
    if !offer.status.send_if_modified(|status| {
        if matches!(status, LazyFileStatus::Pending | LazyFileStatus::Failed(_)) {
            *status = LazyFileStatus::Downloading;
            true
        } else {
            false
        }
    }) {
        return;
    }

    let runtime = offer.runtime.clone();
    let offer = offer.clone();
    runtime.spawn(async move {
        let result = stage_lazy_file_offer(&offer).await;
        match result {
            Ok((engine, paths)) => {
                let paths = Arc::new(paths);
                offer.status.send_replace(LazyFileStatus::Ready(paths.clone()));
                if publish {
                    let _ = tokio::task::spawn_blocking(move || {
                        if offer.session.as_ref().is_some_and(|session| !session.is_active())
                            || (offer.session.is_some()
                                && !evaluate_engine_remote_policy(&engine, &offer.record).should_apply())
                        {
                            return;
                        }
                        if publish_staged_file_urls(&offer, &paths) {
                            engine.note_clipboard_materialized(&offer.record, false);
                        }
                    }).await;
                }
            }
            Err(error) => {
                warn!(%error, "failed staging clipboard files");
                offer.status.send_replace(LazyFileStatus::Failed(Arc::from(error.to_string())));
            }
        }
    });
}

async fn stage_lazy_file_offer(
    offer: &LazyFileOffer,
) -> Result<(Arc<UniSyncEngine>, Vec<PathBuf>), PlatformError> {
    let engine = offer.engine.upgrade()
        .ok_or_else(|| PlatformError::Pasteboard("UniSync has stopped".into()))?;
    let paths = if let Some(session) = &offer.session {
        if !evaluate_engine_remote_policy(&engine, &offer.record).should_apply() {
            return Err(PlatformError::Pasteboard("Current policy disallows this file download".into()));
        }
        session.while_active(engine.stage_file_bundle(&offer.record, &offer.staging_root))
            .await
            .ok_or_else(|| PlatformError::Pasteboard("Clipboard sync was disabled".into()))??
    } else {
        engine.stage_file_bundle(&offer.record, &offer.staging_root).await?
    };
    if paths.is_empty() {
        return Err(PlatformError::Pasteboard("File download produced no paths".into()));
    }
    Ok((engine, paths))
}

fn publish_staged_file_urls(offer: &LazyFileOffer, paths: &[PathBuf]) -> bool {
    write_staged_file_urls(
        &offer.record.id.to_string(),
        paths,
        offer.change_count.load(Ordering::Acquire),
    )
    .is_ok()
}

fn write_staged_file_urls(
    origin: &str,
    paths: &[PathBuf],
    expected_change_count: i64,
) -> Result<i64, PlatformError> {
    if paths.is_empty() {
        return Err(PlatformError::Pasteboard("No staged files are available".into()));
    }
    let mut urls = Vec::new();
    for path in paths {
        let url = url::Url::from_file_path(path)
            .map_err(|_| PlatformError::Pasteboard("Invalid staged file URL".into()))?;
        urls.extend_from_slice(url.as_str().as_bytes());
        urls.push(0);
    }
    let result = unsafe {
        ffi::unisync_macos_pb_write_file_urls(
            origin.as_ptr(),
            origin.len(),
            urls.as_ptr(),
            urls.len(),
            expected_change_count,
        )
    };
    match result {
        -2 => Err(PlatformError::Pasteboard(
            "The clipboard changed while the files were being prepared".into(),
        )),
        status if status < 0 => Err(PlatformError::Pasteboard(
            "Could not publish the prepared files on the clipboard".into(),
        )),
        count => Ok(count),
    }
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
        let Some(entry) = lock_unpoisoned(lazy_registry()).get(&token).cloned() else {
            return -2;
        };
        let status = entry.offer.status.borrow().clone();
        let LazyFileStatus::Ready(paths) = status else {
            start_lazy_file_staging(&entry.offer, true);
            return -3;
        };
        let Some(path) = path_for_root(&paths, &entry.root_name) else {
            return -2;
        };
        let Some(path) = path.to_str() else {
            return -2;
        };
        let boxed = path.as_bytes().to_vec().into_boxed_slice();
        let len = boxed.len();
        let ptr = Box::into_raw(boxed).cast::<u8>();
        unsafe {
            *out_path_ptr = ptr;
            *out_path_len = len;
        }
        0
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
        lock_unpoisoned(lazy_registry()).remove(&token);
    });
}

// -----------------------------------------------------------------------------
// High-Level PasteRecord -> NSPasteboard Writer
// -----------------------------------------------------------------------------

async fn extract_hydrated_text_parts(
    engine: &Arc<UniSyncEngine>,
    record: &PasteRecord,
    plain_text_only: bool,
) -> Result<(Option<String>, Option<String>, Option<String>, Option<Vec<u8>>), PlatformError> {
    let mut plain: Option<String> = None;
    let mut url: Option<String> = None;
    let mut html: Option<String> = None;
    let mut rtf: Option<Vec<u8>> = None;

    let hydrated =
        unisync_desktop_clipboard::hydrate_clipboard_text(engine, record, plain_text_only).await?;
    for rep in hydrated.representations {
        if plain_text_only && matches!(rep.rep_type, PasteType::Html | PasteType::Rtf) {
            continue;
        }
        let Some(bytes) = rep.inline_data else {
            continue;
        };

        match rep.rep_type {
            PasteType::Url => {
                if let Ok(s) = String::from_utf8(bytes) {
                    if url.is_none() && !s.trim().is_empty() {
                        url = Some(s.trim().to_string());
                    }
                    if plain.is_none() {
                        plain = Some(s);
                    }
                }
            }
            PasteType::Text | PasteType::Color if plain.is_none() => {
                plain = String::from_utf8(bytes).ok();
            }
            PasteType::Html if html.is_none() => {
                html = String::from_utf8(bytes).ok();
            }
            PasteType::Rtf if rtf.is_none() => {
                let end = bytes.iter().rposition(|&b| b != 0).map_or(0, |index| index + 1);
                if end > 0 {
                    rtf = Some(bytes[..end].to_vec());
                }
            }
            _ => {}
        }
    }

    if plain.is_none() && url.is_none() && html.is_none() && rtf.is_none() {
        plain = record.plain_text_preview();
    }
    if !plain_text_only && record.primary_type == PasteType::Url && url.is_none() {
        url = plain
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
    }

    Ok((plain, url, html, rtf))
}

static EXPLICIT_WRITE_GENERATION: AtomicU64 = AtomicU64::new(0);
static EXPLICIT_WRITE_COMMIT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn begin_explicit_write() -> u64 {
    EXPLICIT_WRITE_GENERATION.fetch_add(1, Ordering::AcqRel).wrapping_add(1)
}

async fn lock_explicit_write(
    generation: u64,
) -> Result<tokio::sync::MutexGuard<'static, ()>, PlatformError> {
    let guard = EXPLICIT_WRITE_COMMIT.lock().await;
    if generation != EXPLICIT_WRITE_GENERATION.load(Ordering::Acquire) {
        return Err(PlatformError::Pasteboard(
            "A newer clipboard copy superseded this request".into(),
        ));
    }
    Ok(guard)
}

/// Writes only the hydrated plain-text representation of `record` onto `NSPasteboard.general`,
/// hydrating spilled (>64 KiB) text via `engine.load_representation_bytes(...)` when needed.
pub async fn write_record_plain_text_to_pasteboard(
    engine: &Arc<UniSyncEngine>,
    record: &PasteRecord,
) -> Result<i64, PlatformError> {
    let generation = begin_explicit_write();
    let (plain, _, _, _) = extract_hydrated_text_parts(engine, record, true).await?;
    let plain = plain.ok_or_else(|| {
        PlatformError::InvalidArgument("No plain text is available".into())
    })?;
    let _commit = lock_explicit_write(generation).await?;
    let cc = write_text_with_origin(&record.id.to_string(), Some(&plain), None, None)?;
    engine.note_clipboard_materialized(record, true);
    Ok(cc)
}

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
    let generation = begin_explicit_write();
    let origin_tag = record.id.to_string();

    let file_image = UniSyncEngine::large_image_file(record);
    let record = file_image.as_ref().unwrap_or(record);
    let change_count = match record.primary_type {
        PasteType::File => {
            let expected_change_count = current_change_count();
            engine.register_staging_root(&staging_root);
            let paths = engine.stage_file_bundle(record, &staging_root).await?;
            let _commit = lock_explicit_write(generation).await?;
            tokio::task::spawn_blocking(move || {
                write_staged_file_urls(&origin_tag, &paths, expected_change_count)
            })
            .await
            .map_err(|e| PlatformError::Pasteboard(format!("file clipboard write failed: {e}")))?
        }
        PasteType::Image => {
            let img_rep = record
                .representations
                .iter()
                .find(|r| r.rep_type == PasteType::Image)
                .ok_or_else(|| {
                    PlatformError::InvalidArgument("image record missing image representation".into())
                })?;

            if img_rep.blob_ref.is_none() && img_rep.inline_data.is_none() {
                return Err(PlatformError::InvalidArgument(
                    "image representation has neither inline_data nor blob_ref".into(),
                ));
            }
            let bytes = engine
                .load_representation_bytes(record.id, img_rep, Some(record.origin_device_id))
                .await?;

            let origin_clone = origin_tag.clone();
            let mime_clone = img_rep.mime_type.clone();
            let _commit = lock_explicit_write(generation).await?;
            tokio::task::spawn_blocking(move || {
                write_image_with_origin(&origin_clone, &bytes, &mime_clone)
            })
            .await
            .map_err(|e| PlatformError::Pasteboard(format!("image write task failed: {e}")))?
        }
        PasteType::Text | PasteType::Url | PasteType::Html | PasteType::Rtf | PasteType::Color => {
            let (plain, url, html, rtf) =
                extract_hydrated_text_parts(engine, record, false).await?;

            let _commit = lock_explicit_write(generation).await?;
            write_text_with_origin_and_url(
                &origin_tag,
                plain.as_deref(),
                url.as_deref(),
                html.as_deref(),
                rtf.as_deref(),
            )
        }
    }?;

    engine.note_clipboard_materialized(record, false);
    Ok(change_count)
}

// -----------------------------------------------------------------------------
// Sleep/Wake Observer Guard
// -----------------------------------------------------------------------------

struct WakeObserverGuard {
    handle: *mut c_void,
    context: *mut Weak<UniSyncEngine>,
}

unsafe impl Send for WakeObserverGuard {}
unsafe impl Sync for WakeObserverGuard {}

extern "C" fn wake_callback_trampoline(context: *mut c_void) {
    let _ = std::panic::catch_unwind(|| {
        if context.is_null() {
            return;
        }
        let weak = unsafe { &*(context as *const Weak<UniSyncEngine>) };
        if let Some(engine) = weak.upgrade() {
            debug!("macOS didWakeNotification observed; refreshing UniSync connectivity");
            engine.refresh_connectivity();
        }
    });
}

impl WakeObserverGuard {
    fn register(engine: &Arc<UniSyncEngine>) -> Self {
        let boxed = Box::new(Arc::downgrade(engine));
        let context = Box::into_raw(boxed);
        let handle = unsafe {
            ffi::unisync_macos_register_wake_observer(
                wake_callback_trampoline,
                context as *mut c_void,
            )
        };
        if handle.is_null() {
            unsafe {
                drop(Box::from_raw(context));
            }
            return Self {
                handle: std::ptr::null_mut(),
                context: std::ptr::null_mut(),
            };
        }
        Self { handle, context }
    }
}

impl Drop for WakeObserverGuard {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                ffi::unisync_macos_unregister_wake_observer(self.handle);
            }
            self.handle = std::ptr::null_mut();
        }
        if !self.context.is_null() {
            unsafe {
                drop(Box::from_raw(self.context));
            }
            self.context = std::ptr::null_mut();
        }
    }
}

// -----------------------------------------------------------------------------
// MacosClipboardService (200 ms Poller + Remote Incoming Sync Listener)
// -----------------------------------------------------------------------------

/// Background macOS clipboard service bridging `NSPasteboard.general` and [`UniSyncEngine`].
///
/// - Polls `NSPasteboard.general.changeCount` every 200 ms with before/after `changeCount`
///   torn-read verification.
/// - Checks `com.unisync.origin`, password-manager concealment types, user-excluded apps,
///   and Apple Universal Clipboard types before reading payload bytes.
/// - Captures multi-representation text/URL/HTML/RTF, raw HiDPI images, and local file URLs.
/// - Subscribes to `engine.subscribe()` so incoming `EngineEvent::RemotePasteReceived`
///   automatically writes to `NSPasteboard.general` tagged with `com.unisync.origin`.
/// - Holds an App Nap activity assertion and `NSWorkspace.didWakeNotification` observer while active.
pub struct MacosClipboardService {
    engine: Arc<UniSyncEngine>,
    automatic_sync: Arc<AutomaticClipboardSync>,
    privacy_policy: Arc<RwLock<PrivacyPolicyConfig>>,
    staging_root: PathBuf,
    poller_state: Arc<Mutex<MacosPollerState>>,
    shutdown_tx: watch::Sender<bool>,
    poller_task: Option<JoinHandle<()>>,
    remote_task: Option<JoinHandle<()>>,
    _wake_observer: Option<WakeObserverGuard>,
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
    if record.otp_info.is_some() {
        return RemotePastePolicyDecision::HistoryOnly {
            reason: "otp_handled_by_dedicated_worker",
        };
    }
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

    /// Starts the clipboard service with an explicit staging directory and automatic sync setting.
    pub fn start_with_staging_and_automatic_sync(
        engine: Arc<UniSyncEngine>,
        staging_root: PathBuf,
        enabled: bool,
    ) -> Result<Self, PlatformError> {
        Self::start_service(engine, staging_root, enabled)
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
        let privacy_policy = Arc::new(RwLock::new(engine.privacy_config()));
        let wake_observer = WakeObserverGuard::register(&engine);

        let initial_change_count = if enabled { current_change_count() } else { -1 };
        let mut initial_poller =
            MacosPollerState::new(initial_change_count, DEFAULT_MAX_SAME_REV_RETRIES);
        seed_latest_local_hlc(&engine, &mut initial_poller);
        let poller_state = Arc::new(Mutex::new(initial_poller));

        let poll_engine = engine.clone();
        let poll_state = poller_state.clone();
        let poll_sync = automatic_sync.clone();
        let poll_policy = privacy_policy.clone();
        let poller_task = tokio::spawn(async move {
            run_pasteboard_poller(
                poll_engine,
                poll_state,
                poll_sync,
                poll_policy,
                shutdown_rx_poll,
            )
            .await;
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
            privacy_policy,
            staging_root,
            poller_state,
            shutdown_tx,
            poller_task: Some(poller_task),
            remote_task: Some(remote_task),
            _wake_observer: Some(wake_observer),
        })
    }

    /// Updates the live privacy policy evaluated BEFORE and AFTER reading pasteboard payloads.
    pub fn set_privacy_policy(&self, policy: PrivacyPolicyConfig) {
        let mut guard = write_unpoisoned(&self.privacy_policy);
        *guard = policy;
    }

    /// Returns a snapshot of the currently active privacy policy.
    pub fn privacy_policy(&self) -> PrivacyPolicyConfig {
        read_unpoisoned(&self.privacy_policy).clone()
    }

    pub fn set_automatic_sync(&self, enabled: bool) {
        self.automatic_sync.set_enabled(enabled, || {
            let mut poller = lock_unpoisoned(&self.poller_state);
            let count = current_change_count();
            if poller.should_poll(count) {
                poller.record_baseline(count);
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
            write_record_plain_text_to_pasteboard(&self.engine, record).await?
        } else {
            write_record_to_pasteboard_with_staging(
                &self.engine,
                record,
                self.staging_root.clone(),
            )
            .await?
        };
        lock_unpoisoned(&self.poller_state).record_self_write(change_count);
        Ok(change_count)
    }

    /// Gracefully stops both background tasks and releases macOS wake/activity guards.
    pub async fn stop(mut self) {
        let _ = self.shutdown_tx.send(true);
        if let Some(h) = self.poller_task.take() {
            let _ = h.await;
        }
        if let Some(h) = self.remote_task.take() {
            let _ = h.await;
        }
        self._wake_observer.take();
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
        self._wake_observer.take();
    }
}

async fn run_pasteboard_poller(
    engine: Arc<UniSyncEngine>,
    poller_state: Arc<Mutex<MacosPollerState>>,
    automatic_sync: Arc<AutomaticClipboardSync>,
    privacy_policy: Arc<RwLock<PrivacyPolicyConfig>>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let mut interval = tokio::time::interval(POLL_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut activity_guard = None;

    loop {
        if *shutdown_rx.borrow() {
            break;
        }
        if automatic_sync.session().is_none() {
            activity_guard.take();
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
                _ = automatic_sync.wait_until_enabled() => {}
            }
            continue;
        }
        activity_guard.get_or_insert_with(|| {
            BackgroundActivityGuard::begin("UniSync background clipboard sync")
        });
        tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    break;
                }
            }
            _ = interval.tick() => {
                let Some(session) = automatic_sync.session() else { continue };
                let Some(count) = session.commit(current_change_count) else { continue };
                if !lock_unpoisoned(&poller_state).should_poll(count) {
                    continue;
                }

                // Step 1: Probe metadata ONLY with torn-read verification before touching payload bytes.
                // Do NOT advance committed_change_count until Step 2 finishes or policy ignores!
                let Some(probe_res) = session.while_active(probe_with_torn_read_retry()).await else {
                    continue;
                };
                let Some(probe_res) = probe_res else {
                    let Some(retry) = session.commit(|| {
                        lock_unpoisoned(&poller_state).record_transient_failure(count)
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

                // Block self-origin, excluded-app, and password-manager/concealed pasteboards
                // against the LIVE privacy policy BEFORE reading payload bytes!
                let live_policy = read_unpoisoned(&privacy_policy).clone();
                let pre_decision = evaluate_capture_policy(&probe_res.probe, &live_policy);
                if let CaptureDecision::Ignore { reason } = pre_decision {
                    session.commit(|| {
                        let mut st = lock_unpoisoned(&poller_state);
                        if reason == "self_origin_marker" || reason == "capture_disabled" {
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
                        lock_unpoisoned(&poller_state).record_ignored(probe_res.after_change_count);
                    });
                    continue;
                }

                // Step 2: Read full multi-representation snapshot with torn-read verification.
                let Some(snapshot) = session.while_active(read_snapshot_with_torn_read_retry()).await else {
                    continue;
                };
                let Some(snapshot) = snapshot else {
                    let Some(retry) = session.commit(|| {
                        lock_unpoisoned(&poller_state).record_transient_failure(probe_res.after_change_count)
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

                // Re-verify against the LIVE privacy policy in case changeCount or policy moved
                // between probe and snapshot.
                let live_policy = read_unpoisoned(&privacy_policy).clone();
                let post_decision = evaluate_capture_policy(&snapshot.probe, &live_policy);
                if let CaptureDecision::Ignore { reason } = post_decision {
                    session.commit(|| {
                        let mut st = lock_unpoisoned(&poller_state);
                        if reason == "self_origin_marker" || reason == "capture_disabled" {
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
                            let mut poller = lock_unpoisoned(&poller_state);
                            match dispatched {
                                DispatchOutcome::Captured(hlc) => {
                                    poller.record_local_capture(snap_cc, hlc);
                                }
                                DispatchOutcome::RejectedByEngine => {
                                    poller.record_ignored_local(snap_cc, now_unix_ms());
                                }
                                DispatchOutcome::Failed => {
                                    poller.record_captured(snap_cc);
                                }
                                DispatchOutcome::Empty => {
                                    poller.record_transient_failure(snap_cc);
                                }
                            }
                        });
                    }
                    MacosSnapshotDisposition::IgnoreEmpty => {
                        session.commit(|| {
                            lock_unpoisoned(&poller_state).record_ignored(snap_cc);
                        });
                    }
                    MacosSnapshotDisposition::RetryPromisedPayload => {
                        let Some(retry) = session.commit(|| {
                            lock_unpoisoned(&poller_state).record_transient_failure(snap_cc)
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
        let probe_res = tokio::task::spawn_blocking(probe_pasteboard).await;
        match probe_res {
            Ok(Ok(res)) if !res.torn_read => return Some(res),
            Ok(Ok(res)) => {
                debug!(
                    attempt,
                    before = res.before_change_count,
                    after = res.after_change_count,
                    "pasteboard probe torn read detected; retrying"
                );
                tokio::time::sleep(TORN_READ_RETRY_DELAY).await;
            }
            Ok(Err(err)) => {
                debug!(attempt, error = %err, "pasteboard probe error; retrying");
                tokio::time::sleep(TORN_READ_RETRY_DELAY).await;
            }
            Err(join_err) => {
                debug!(attempt, error = %join_err, "pasteboard probe task failed; retrying");
                tokio::time::sleep(TORN_READ_RETRY_DELAY).await;
            }
        }
    }
    None
}

async fn read_snapshot_with_torn_read_retry() -> Option<PasteboardSnapshot> {
    for attempt in 0..=MAX_TORN_READ_RETRIES {
        // Offload snapshot reads (including ImageIO decode/transcoding) off Tokio async workers.
        let snap_res = tokio::task::spawn_blocking(read_pasteboard_snapshot).await;
        match snap_res {
            Ok(Ok(snap)) if !snap.torn_read => return Some(snap),
            Ok(Ok(snap)) => {
                debug!(
                    attempt,
                    before = snap.before_change_count,
                    after = snap.after_change_count,
                    "pasteboard snapshot torn read detected; retrying"
                );
                tokio::time::sleep(TORN_READ_RETRY_DELAY).await;
            }
            Ok(Err(err)) => {
                debug!(attempt, error = %err, "pasteboard snapshot read error; retrying");
                tokio::time::sleep(TORN_READ_RETRY_DELAY).await;
            }
            Err(join_err) => {
                debug!(attempt, error = %join_err, "pasteboard snapshot task failed; retrying");
                tokio::time::sleep(TORN_READ_RETRY_DELAY).await;
            }
        }
    }
    None
}

enum DispatchOutcome {
    Captured(unisync_protocol::HlcTimestamp),
    RejectedByEngine,
    Failed,
    Empty,
}

async fn dispatch_snapshot_to_engine(
    engine: &Arc<UniSyncEngine>,
    snapshot: PasteboardSnapshot,
    existing_paths: Vec<PathBuf>,
    selection: MacosCaptureSelection,
) -> DispatchOutcome {
    match selection {
        MacosCaptureSelection::Files => match engine
            .capture_local_files(existing_paths, &snapshot.probe)
            .await
        {
            Ok(Some(rec)) => DispatchOutcome::Captured(rec.updated_hlc),
            Ok(None) => DispatchOutcome::RejectedByEngine,
            Err(err) => {
                warn!(error = %err, "failed to capture local files/folders");
                DispatchOutcome::Failed
            }
        },
        MacosCaptureSelection::Image => {
            if let Some(mut img) = snapshot.image {
                if img.mime_type == "image/tiff" {
                    match tokio::task::spawn_blocking(move || compress_tiff_capture(img)).await {
                        Ok(compressed) => img = compressed,
                        Err(error) => {
                            warn!(%error, "clipboard image preparation failed");
                            return DispatchOutcome::Failed;
                        }
                    }
                }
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
                    Ok(Some(rec)) => DispatchOutcome::Captured(rec.updated_hlc),
                    Ok(None) => DispatchOutcome::RejectedByEngine,
                    Err(err) => {
                        warn!(error = %err, "failed to capture local image");
                        DispatchOutcome::Failed
                    }
                }
            } else {
                DispatchOutcome::Empty
            }
        }
        MacosCaptureSelection::RichText => {
            let plain = snapshot.plain_text.unwrap_or_default();
            let mut html = snapshot.html;
            let mut rtf = snapshot.rtf;
            unisync_desktop_clipboard::fit_rich_text_to_capture_limit(&plain, &mut html, &mut rtf);
            match engine
                .capture_local_text(plain, html, rtf, &snapshot.probe)
                .await
            {
                Ok(Some(rec)) => DispatchOutcome::Captured(rec.updated_hlc),
                Ok(None) => DispatchOutcome::RejectedByEngine,
                Err(err) => {
                    warn!(error = %err, "failed to capture local text");
                    DispatchOutcome::Failed
                }
            }
        }
        MacosCaptureSelection::Empty => DispatchOutcome::Empty,
    }
}

fn compress_tiff_capture(mut captured: CapturedImage) -> CapturedImage {
    use image::{ImageFormat, ImageReader, Limits};
    use std::io::Cursor;

    let mut reader = ImageReader::with_format(Cursor::new(&captured.bytes), ImageFormat::Tiff);
    let mut limits = Limits::default();
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    if let Ok(image) = reader.decode() {
        let mut png = Cursor::new(Vec::new());
        if image.write_to(&mut png, ImageFormat::Png).is_ok()
            && png.get_ref().len() < captured.bytes.len()
        {
            captured.bytes = png.into_inner();
            captured.mime_type = "image/png".into();
        }
    }
    captured
}

enum PreparedMacosRemoteWrite {
    Files(Vec<PathBuf>),
    Image {
        bytes: Vec<u8>,
        mime_type: String,
    },
    Text {
        plain: Option<String>,
        url: Option<String>,
        html: Option<String>,
        rtf: Option<Vec<u8>>,
    },
}

async fn prepare_passive_macos_remote_write(
    engine: &Arc<UniSyncEngine>,
    record: &PasteRecord,
    staging_root: &Path,
) -> Result<PreparedMacosRemoteWrite, PlatformError> {
    if record.otp_info.is_some() {
        return Err(PlatformError::InvalidArgument(
            "passive remote OTP writes are handled by the dedicated OTP worker".into(),
        ));
    }
    match record.primary_type {
        PasteType::File => {
            record
                .validate_file_paths()
                .map_err(PlatformError::InvalidArgument)?;
            // Advertise the file URLs only after the bundle is ready for its first paste.
            let paths = unisync_desktop_clipboard::stage_automatic_clipboard_files(
                engine,
                record,
                staging_root,
                staging_root,
            )
            .await?;
            if paths.is_empty() {
                return Err(PlatformError::Pasteboard("No staged files are available".into()));
            }
            Ok(PreparedMacosRemoteWrite::Files(paths))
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

            if img_rep.blob_ref.is_none() && img_rep.inline_data.is_none() {
                return Err(PlatformError::InvalidArgument(
                    "image representation has neither inline_data nor blob_ref".into(),
                ));
            }
            let bytes = engine
                .load_representation_bytes(record.id, img_rep, Some(record.origin_device_id))
                .await?;

            let mime = img_rep.mime_type.clone();
            let validated_bytes = tokio::task::spawn_blocking(move || {
                validate_and_resolve_image_write(&bytes, &mime)
                    .map_err(|msg| PlatformError::InvalidArgument(msg.into()))?;
                Ok::<Vec<u8>, PlatformError>(bytes)
            })
            .await
            .map_err(|e| PlatformError::Pasteboard(format!("image validation task failed: {e}")))??;

            Ok(PreparedMacosRemoteWrite::Image {
                bytes: validated_bytes,
                mime_type: img_rep.mime_type.clone(),
            })
        }
        PasteType::Text | PasteType::Url | PasteType::Color | PasteType::Html | PasteType::Rtf => {
            prepare_macos_remote_text(engine, record).await
        }
    }
}

async fn prepare_macos_remote_text(
    engine: &Arc<UniSyncEngine>,
    record: &PasteRecord,
) -> Result<PreparedMacosRemoteWrite, PlatformError> {
    let (plain, url, html, rtf) = extract_hydrated_text_parts(engine, record, false).await?;
    Ok(PreparedMacosRemoteWrite::Text { plain, url, html, rtf })
}

// A download can finish before, during, or after a live fetch fails. Remember only
// the latest live revision, never its bytes or an owning reference to the sync session.
struct PendingImage {
    item: Uuid,
    revision: HlcTimestamp,
    change_count: i64,
    session: Weak<ClipboardSyncSession>,
    deadline: Instant,
}

type PendingImageSlot = PendingImageRetryState<Uuid, PendingImage>;

impl PendingImage {
    fn resolve(
        pending: &mut PendingImageSlot,
        engine: &UniSyncEngine,
        event: EngineEvent,
    ) -> Option<(PasteRecord, Option<Self>)> {
        match event {
            EngineEvent::RemotePasteReceived(record) => {
                if record.otp_info.is_some() {
                    return None;
                }
                if pending.should_skip_older_remote(record.updated_hlc, false) {
                    return None;
                }
                pending.clear();
                Some((record, None))
            }
            EngineEvent::ClipboardDownloadAvailabilityChanged(id) => {
                // Availability alone is history-only. If a live fetch is currently in flight,
                // latch availability inside `PendingImageRetryState` so an imminent engine failure
                // immediately triggers a retry instead of discarding the event; otherwise consume
                // a matching failed live fetch once without resetting its pasteboard baseline.
                match pending.on_availability_changed(id) {
                    AvailabilityOutcome::ReadyToRetry(image) => {
                        let record = engine.downloaded_clipboard_image(id, image.revision)?;
                        Some((record, Some(image)))
                    }
                    AvailabilityOutcome::RecordedForInFlight | AvailabilityOutcome::Ignored => None,
                }
            }
            EngineEvent::ClipboardDownloadPolicyChanged
            | EngineEvent::SpacesChanged(_)
            | EngineEvent::CircleUpdated { .. } => {
                pending.clear();
                None
            }
            _ => None,
        }
    }

    fn resolve_ready_retry(
        pending: &mut PendingImageSlot,
        engine: &UniSyncEngine,
        attempt_id: u64,
    ) -> Option<(PasteRecord, Self, Arc<ClipboardSyncSession>)> {
        let (id, image) = pending.take_awaiting_for_attempt(attempt_id)?;
        let session = image.session.upgrade()?;
        let record = engine.downloaded_clipboard_image(id, image.revision)?;
        Some((record, image, session))
    }

    fn can_retry(&self, session: &Arc<ClipboardSyncSession>, change_count: i64) -> bool {
        self.change_count == change_count
            && Instant::now() < self.deadline
            && self.session.ptr_eq(&Arc::downgrade(session))
    }
}

/// Ensures an in-flight passive remote prepare task is aborted immediately if superseded by a
/// newer remote paste or local clipboard capture, or when `run_remote_paste_applier` shuts down.
struct AbortOnDrop(Option<JoinHandle<()>>);

impl AbortOnDrop {
    fn is_running(&self) -> bool {
        self.0.as_ref().is_some_and(|handle| !handle.is_finished())
    }

    fn abort(&self) {
        if let Some(prev) = &self.0 {
            prev.abort();
        }
    }

    async fn next_baseline(
        &mut self,
        poller: &Mutex<MacosPollerState>,
        incoming: HlcTimestamp,
        read_count: impl Fn() -> Option<i64>,
    ) -> Result<i64, &'static str> {
        // Aborting a task cannot interrupt a synchronous native commit. Join it
        // without holding a session or poller lock so AppKit can finish the write
        // and the worker can publish its revision before we admit the next paste.
        let observed = if let Some(previous) = self.0.take().filter(|task| !task.is_finished()) {
            let before = read_count();
            previous.abort();
            let _ = previous.await;
            Some(before.ok_or("inactive_session")?)
        } else {
            None
        };
        let current = read_count().ok_or("inactive_session")?;
        let poller = lock_unpoisoned(poller);
        if let Some(before) = observed {
            // Only an automatic delivery can advance the baseline while waiting.
            poller.can_commit_remote_paste(before, current, incoming)?;
        }
        poller.can_accept_remote_paste(current, incoming)?;
        Ok(current)
    }
}

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.abort();
    }
}

async fn run_remote_paste_applier(
    engine: Arc<UniSyncEngine>,
    staging_root: PathBuf,
    poller_state: Arc<Mutex<MacosPollerState>>,
    mut events: ClipboardSyncEvents,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let pending: Arc<Mutex<PendingImageSlot>> = Arc::new(Mutex::new(PendingImageRetryState::new()));
    let (retry_tx, mut retry_rx) = mpsc::unbounded_channel::<u64>();
    let mut active_prepare = AbortOnDrop(None);

    loop {
        let next_work: Option<(PasteRecord, Option<PendingImage>, Arc<ClipboardSyncSession>)> =
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                    None
                }
                Some(ready_attempt_id) = retry_rx.recv() => {
                    let mut pending_guard = lock_unpoisoned(&pending);
                    PendingImage::resolve_ready_retry(&mut pending_guard, &engine, ready_attempt_id)
                        .map(|(record, image, session)| (record, Some(image), session))
                }
                ev = events.recv() => {
                    let Some((event, session)) = ev else { break };
                    match event {
                        EngineEvent::LocalPasteCaptured(local_rec) => {
                            let should_abort = lock_unpoisoned(&pending)
                                .on_local_capture(local_rec.updated_hlc, active_prepare.is_running());
                            lock_unpoisoned(&poller_state)
                                .record_local_hlc(local_rec.updated_hlc);
                            if should_abort {
                                active_prepare.abort();
                            }
                            None
                        }
                        EngineEvent::RemotePasteReceived(record) => {
                            if !session.is_active() {
                                None
                            } else if record.otp_info.is_some() {
                                // Automatic OTP clipboard writes are consolidated in the Desktop
                                // OTP worker (which enforces auto_copy, work_safe, suppression,
                                // expiry, and Paste Stack guards).
                                debug!(
                                    item_id = %record.id,
                                    "skipped passive macOS remote OTP write; handled by dedicated OTP worker"
                                );
                                None
                            } else {
                                let mut pending_guard = lock_unpoisoned(&pending);
                                if pending_guard.should_skip_older_remote(
                                    record.updated_hlc,
                                    active_prepare.is_running(),
                                ) {
                                    debug!(
                                        item_id = %record.id,
                                        "skipped out-of-order older remote macOS paste while newer paste or retry is active"
                                    );
                                    None
                                } else {
                                    pending_guard.clear();
                                    Some((record, None, session))
                                }
                            }
                        }
                        event => {
                            let resolved = {
                                let mut pending_guard = lock_unpoisoned(&pending);
                                PendingImage::resolve(&mut pending_guard, &engine, event)
                            };
                            resolved.map(|(record, retry)| (record, retry, session))
                        }
                    }
                }
            };

        let Some((record, retry, session)) = next_work else {
            continue;
        };
        if !session.is_active() {
            continue;
        }
        if record.otp_info.is_some() {
            debug!(
                item_id = %record.id,
                "skipped passive macOS remote OTP write; handled by dedicated OTP worker"
            );
            continue;
        }
        if lock_unpoisoned(&pending)
            .should_skip_older_remote(record.updated_hlc, active_prepare.is_running())
        {
            debug!(
                item_id = %record.id,
                "skipped out-of-order older remote macOS paste while newer paste or retry is active"
            );
            continue;
        }
        // A history-only arrival leaves the clipboard alone unless it also has allowed text.
        let record = if evaluate_engine_remote_policy(&engine, &record).should_apply() {
            record
        } else {
            let Some(text) = unisync_desktop_clipboard::file_clipboard_text_fallback(&record)
                .filter(|text| evaluate_engine_remote_policy(&engine, text).should_apply())
            else {
                continue;
            };
            text
        };

        // 2. Settle any native commit before recording the next baseline.
        let baseline_cc = match active_prepare
            .next_baseline(&poller_state, record.updated_hlc, || {
                session.commit(current_change_count)
            })
            .await
        {
            Ok(count) => count,
            Err(reason) => {
                debug!(item_id = %record.id, reason, "skipped automatic macOS remote paste");
                continue;
            }
        };
        if retry
            .as_ref()
            .is_some_and(|p| !p.can_retry(&session, baseline_cc))
        {
            continue;
        }

        // 3. Register monotonic preparation generation and live image in-flight state BEFORE
        //    spawning async prep so any `ClipboardDownloadAvailabilityChanged` arriving before
        //    or during prep is retained and any late completion from an older superseded
        //    preparation can never overwrite or invalidate a newer pending retry.
        let file_image = UniSyncEngine::large_image_file(&record);
        let started = Instant::now();
        let (prep_gen, attempt_id) = if retry.is_none()
            && file_image.is_none()
            && record.primary_type == PasteType::Image
        {
            let (generation, id) = lock_unpoisoned(&pending).begin_image_prepare(
                record.updated_hlc,
                record.id,
                PendingImage {
                    item: record.id,
                    revision: record.updated_hlc,
                    change_count: baseline_cc,
                    session: Arc::downgrade(&session),
                    deadline: started + Duration::from_secs(15),
                },
            );
            (generation, Some(id))
        } else {
            let generation = lock_unpoisoned(&pending).begin_prepare(record.updated_hlc);
            (generation, None)
        };

        // 4. Prepare and apply asynchronously in a single latest-wins cancellable
        //    task so multi-MB remote image pulls never stall `events.recv()`.
        let prep_engine = engine.clone();
        let prep_staging = staging_root.clone();
        let prep_poller = poller_state.clone();
        let prep_pending = pending.clone();
        let prep_retry_tx = retry_tx.clone();
        let prep_task = tokio::spawn(async move {
            let native_record = file_image.as_ref().unwrap_or(&record);
            let Some((fallback, prepared)) = session
                .while_active(async {
                    let prepared =
                        prepare_passive_macos_remote_write(&prep_engine, native_record, &prep_staging)
                            .await;
                    if prepared.is_err() {
                        if let Some(text) =
                            unisync_desktop_clipboard::file_clipboard_text_fallback(&record)
                                .filter(|text| evaluate_engine_remote_policy(&prep_engine, text).should_apply())
                        {
                            let prepared = prepare_macos_remote_text(&prep_engine, &text).await;
                            return (Some(text), prepared);
                        }
                    }
                    (None, prepared)
                })
                .await
            else {
                lock_unpoisoned(&prep_pending).finish_prepare(prep_gen, attempt_id);
                return;
            };
            let record = fallback.as_ref().unwrap_or(&record);
            let native_record = fallback.as_ref().unwrap_or(native_record);
            let prepared = match prepared {
                Ok(prepared) => {
                    if !lock_unpoisoned(&prep_pending).can_commit_generation(prep_gen) {
                        debug!(
                            item_id = %record.id,
                            "dropped stale prepared macOS remote paste superseded by newer revision"
                        );
                        return;
                    }
                    prepared
                }
                Err(err) => {
                    let ready_retry_id = if matches!(err, PlatformError::Engine(_))
                        && session.is_active()
                        && current_change_count() == baseline_cc
                    {
                        lock_unpoisoned(&prep_pending)
                            .finish_prepare_retryable_err(prep_gen, attempt_id)
                    } else {
                        lock_unpoisoned(&prep_pending).finish_prepare(prep_gen, attempt_id);
                        None
                    };
                    warn!(
                        item_id = %record.id,
                        error = %err,
                        "failed to prepare remote paste for NSPasteboard"
                    );
                    if let Some(ready_id) = ready_retry_id {
                        let _ = prep_retry_tx.send(ready_id);
                    }
                    return;
                }
            };

            let committed = session.commit(|| {
                // 5. Final guard right BEFORE destructive NSPasteboard.clearContents() write.
                if !lock_unpoisoned(&prep_pending).can_commit_generation(prep_gen) {
                    debug!(
                        item_id = %record.id,
                        "aborted stale macOS remote paste before write after supersession"
                    );
                    return;
                }
                if !evaluate_engine_remote_policy(&prep_engine, &record).should_apply() {
                    lock_unpoisoned(&prep_pending).finish_prepare(prep_gen, attempt_id);
                    debug!(
                        item_id = %record.id,
                        "aborted macOS remote paste before write after policy changed"
                    );
                    return;
                }
                if retry.as_ref().is_some_and(|image| {
                    prep_engine
                        .downloaded_clipboard_image(image.item, image.revision)
                        .is_none()
                }) {
                    lock_unpoisoned(&prep_pending).finish_prepare(prep_gen, attempt_id);
                    return;
                }
                let current_cc = current_change_count();
                if retry
                    .as_ref()
                    .is_some_and(|p| !p.can_retry(&session, current_cc))
                {
                    lock_unpoisoned(&prep_pending).finish_prepare(prep_gen, attempt_id);
                    return;
                }
                if let Err(reason) = lock_unpoisoned(&prep_poller).can_commit_remote_paste(
                    baseline_cc,
                    current_cc,
                    record.updated_hlc,
                ) {
                    lock_unpoisoned(&prep_pending).finish_prepare(prep_gen, attempt_id);
                    debug!(
                        item_id = %record.id,
                        reason,
                        "aborted macOS remote paste before write due to newer local clipboard revision"
                    );
                    return;
                }

                let origin_tag = record.id.to_string();
                let write_res = match prepared {
                    PreparedMacosRemoteWrite::Files(paths) => {
                        write_staged_file_urls(&origin_tag, &paths, current_cc)
                    }
                    PreparedMacosRemoteWrite::Image { bytes, mime_type } => {
                        write_image_if_unchanged(&origin_tag, &bytes, &mime_type, Some(current_cc))
                    }
                    PreparedMacosRemoteWrite::Text {
                        plain,
                        url,
                        html,
                        rtf,
                    } => write_text_if_unchanged(
                        &origin_tag,
                        plain.as_deref(),
                        url.as_deref(),
                        html.as_deref(),
                        rtf.as_deref(),
                        Some(current_cc),
                    ),
                };

                match write_res {
                    Ok(change_count) => {
                        prep_engine.note_clipboard_materialized(&record, false);
                        lock_unpoisoned(&prep_poller)
                            .record_remote_applied(change_count, record.updated_hlc);
                    }
                    Err(err) => {
                        warn!(
                            item_id = %record.id,
                            error = %err,
                            "failed to apply remote paste to NSPasteboard"
                        );
                    }
                }
                lock_unpoisoned(&prep_pending).finish_prepare(prep_gen, attempt_id);
            });
            if committed.is_none() {
                lock_unpoisoned(&prep_pending).finish_prepare(prep_gen, attempt_id);
            }
        });
        active_prepare = AbortOnDrop(Some(prep_task));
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

#[cfg(test)]
mod tests {
    use super::*;
    use unisync_core::EngineConfig;

    #[tokio::test]
    async fn supersession_waits_for_native_commit_and_preserves_intervening_copies() {
        use std::sync::atomic::AtomicI64;

        let peer = DeviceId::from_ed25519_pub(&[9; 32]);
        let older = HlcTimestamp::new(1000, 0, peer);
        let newer = HlcTimestamp::new(2000, 0, peer);
        for intervening_copy in [false, true] {
            let poller = Arc::new(Mutex::new(MacosPollerState::new(10, 3)));
            let count = Arc::new(AtomicI64::new(10));
            let (started, ready) = tokio::sync::oneshot::channel();
            let (resume, paused) = std::sync::mpsc::channel();
            let state = poller.clone();
            let native = count.clone();
            // A has passed its generation check and cannot be cancelled inside AppKit.
            let mut active = AbortOnDrop(Some(tokio::task::spawn_blocking(move || {
                started.send(()).unwrap();
                paused.recv_timeout(Duration::from_secs(5)).unwrap();
                native.store(11, Ordering::SeqCst);
                lock_unpoisoned(&state).record_remote_applied(11, older);
                if intervening_copy {
                    native.store(12, Ordering::SeqCst);
                    lock_unpoisoned(&state).record_captured(12);
                }
            })));
            ready.await.unwrap();
            let baseline =
                active.next_baseline(&poller, newer, || Some(count.load(Ordering::SeqCst)));
            tokio::pin!(baseline);
            tokio::select! {
                biased;
                result = &mut baseline => panic!("B admitted before A finished: {result:?}"),
                _ = std::future::ready(()) => {}
            }
            resume.send(()).unwrap();
            if intervening_copy {
                assert_eq!(baseline.await, Err("local_pasteboard_changed_before_write"));
                continue;
            }
            let expected = baseline.await.unwrap();
            assert_eq!(expected, 11);

            // A new image must also latch the settled count for early availability.
            let mut images = PendingImageRetryState::new();
            let (generation, attempt) = images.begin_image_prepare(newer, 1, expected);
            assert_eq!(
                images.on_availability_changed(1),
                AvailabilityOutcome::RecordedForInFlight
            );
            assert_eq!(
                images.finish_prepare_retryable_err(generation, Some(attempt)),
                Some(attempt)
            );
            assert_eq!(images.take_awaiting_for_attempt(attempt), Some((1, 11)));

            assert!(count
                .compare_exchange(expected, 12, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok());
        }
    }

    #[test]
    fn native_text_commit_rejects_stale_and_competing_writes() {
        // Exercise the Swift critical section with a synthetic revision only.
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().join("main.swift");
        let test = dir.path().join("text-commit");
        fs::write(
            &main,
            r#"
import Foundation

final class Revision: @unchecked Sendable {
    private let lock = NSLock()
    private var count: Int64 = 0
    func read() -> Int64 { lock.withLock { count } }
    func advance() -> Int64 { lock.withLock { count += 1; return count } }
}

let revision = Revision()
DispatchQueue.concurrentPerform(iterations: 16) { _ in
    let result = commitPasteboardText(expectedChangeCount: 0, currentChangeCount: revision.read) {
        Thread.sleep(forTimeInterval: 0.01)
        return revision.advance()
    }
    precondition(result == 1 || result == -2)
}
precondition(revision.read() == 1)
let stale = commitPasteboardText(expectedChangeCount: 0, currentChangeCount: revision.read) {
    fatalError("stale text cleared a newer copy")
}
precondition(stale == -2)
let local = commitPasteboardText(expectedChangeCount: -1, currentChangeCount: revision.read,
                                 replace: revision.advance)
precondition(local == 2)
"#,
        )
        .unwrap();
        assert!(std::process::Command::new("swiftc")
            .args(["-swift-version", "6"])
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("swift/MacosApi.swift"))
            .arg(main)
            .arg("-o")
            .arg(&test)
            .status()
            .unwrap()
            .success());
        assert!(std::process::Command::new(test).status().unwrap().success());
    }

    #[tokio::test]
    async fn image_retry_requires_the_original_live_copy_and_unchanged_pasteboard() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = EngineConfig::default_for(
            dir.path().to_owned(),
            "Test Mac".into(),
            PlatformKind::MacOs,
        );
        config.bind_addr = "127.0.0.1:0".parse().unwrap();
        config.enable_mdns = false;
        config.enable_iroh = false;
        let engine = UniSyncEngine::start(config).await.unwrap();
        let sync = AutomaticClipboardSync::new(engine.clone(), true);
        let session = sync.session().unwrap();
        let record = engine
            .capture_local_image(
                vec![1; 100],
                "image/jpeg".into(),
                None,
                None,
                None,
                &ClipboardProbe::default(),
            )
            .await
            .unwrap()
            .unwrap();
        let failed = || {
            let mut slot = PendingImageSlot::new();
            let attempt = slot.begin_in_flight(
                record.id,
                PendingImage {
                    item: record.id,
                    revision: record.updated_hlc,
                    change_count: 42,
                    session: Arc::downgrade(&session),
                    deadline: Instant::now() + Duration::from_secs(15),
                },
            );
            assert!(slot.finish_in_flight_retryable_err(attempt).is_none());
            slot
        };
        let downloaded = EngineEvent::ClipboardDownloadAvailabilityChanged(record.id);
        let mut pending = failed();
        let other = EngineEvent::ClipboardDownloadAvailabilityChanged(Uuid::new_v4());
        assert!(PendingImage::resolve(&mut pending, &engine, other).is_none());
        let (_, retry) = PendingImage::resolve(&mut pending, &engine, downloaded.clone()).unwrap();
        let mut retry = retry.unwrap();
        assert!(retry.can_retry(&session, 42));
        assert!(!retry.can_retry(&session, 43));
        assert!(PendingImage::resolve(&mut pending, &engine, downloaded.clone()).is_none());

        pending = failed();
        let changed = EngineEvent::ClipboardDownloadPolicyChanged;
        assert!(PendingImage::resolve(&mut pending, &engine, changed).is_none());
        assert!(PendingImage::resolve(&mut pending, &engine, downloaded.clone()).is_none());
        pending = failed();
        let next = EngineEvent::RemotePasteReceived(record.clone());
        assert!(PendingImage::resolve(&mut pending, &engine, next)
            .unwrap()
            .1
            .is_none());
        assert!(pending.is_idle());

        // Early availability arriving BEFORE/DURING async prep finishes must be retained and
        // trigger an immediate ready retry when live prep fails with a retryable engine error.
        let mut early_pending = PendingImageSlot::new();
        let attempt = early_pending.begin_in_flight(
            record.id,
            PendingImage {
                item: record.id,
                revision: record.updated_hlc,
                change_count: 42,
                session: Arc::downgrade(&session),
                deadline: Instant::now() + Duration::from_secs(15),
            },
        );
        assert!(PendingImage::resolve(&mut early_pending, &engine, downloaded).is_none());
        let ready_id = early_pending
            .finish_in_flight_retryable_err(attempt)
            .expect("early availability during async prep must trigger immediate retry");
        let (retry_rec, early_retry, retry_session) =
            PendingImage::resolve_ready_retry(&mut early_pending, &engine, ready_id)
                .expect("ready retry must resolve downloaded image");
        assert_eq!(retry_rec.id, record.id);
        assert!(early_retry.can_retry(&retry_session, 42));
        assert!(PendingImage::resolve_ready_retry(&mut early_pending, &engine, ready_id).is_none());

        sync.set_enabled(false, || {});
        sync.set_enabled(true, || {});
        assert!(!retry.can_retry(&sync.session().unwrap(), 42));
        retry.deadline = Instant::now();
        assert!(!retry.can_retry(&session, 42));
        engine.shutdown();
    }
}
