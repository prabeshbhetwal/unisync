use crate::ffi;
use crate::PlatformError;
use serde::Deserialize;
use std::collections::HashMap;
use std::ffi::c_void;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};
use unisync_core::{
    evaluate_capture_policy, CaptureDecision, ClipboardProbe, EngineEvent, PrivacyPolicyConfig,
    UniSyncEngine,
};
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
    let mut cursor = 0usize;

    let read_exact = |cur: &mut usize, n: usize| -> Result<&[u8], PlatformError> {
        if *cur + n > data.len() {
            return Err(PlatformError::Serialization(
                "truncated pasteboard snapshot frame".into(),
            ));
        }
        let slice = &data[*cur..*cur + n];
        *cur += n;
        Ok(slice)
    };

    let before_change_count = i64::from_le_bytes(read_exact(&mut cursor, 8)?.try_into().unwrap());
    let after_change_count = i64::from_le_bytes(read_exact(&mut cursor, 8)?.try_into().unwrap());
    let torn_read = read_exact(&mut cursor, 1)?[0] != 0;
    let _flags = read_exact(&mut cursor, 1)?[0];
    let image_width = u32::from_le_bytes(read_exact(&mut cursor, 4)?.try_into().unwrap());
    let image_height = u32::from_le_bytes(read_exact(&mut cursor, 4)?.try_into().unwrap());

    let read_opt_field = |cur: &mut usize| -> Result<Option<Vec<u8>>, PlatformError> {
        let len = u32::from_le_bytes(read_exact(cur, 4)?.try_into().unwrap());
        if len == u32::MAX {
            Ok(None)
        } else {
            Ok(Some(read_exact(cur, len as usize)?.to_vec()))
        }
    };

    let types_json = read_opt_field(&mut cursor)?;
    let source_app_id = read_opt_field(&mut cursor)?
        .and_then(|b| String::from_utf8(b).ok())
        .filter(|s| !s.is_empty());
    let source_app_name = read_opt_field(&mut cursor)?
        .and_then(|b| String::from_utf8(b).ok())
        .filter(|s| !s.is_empty());
    let plain_text = read_opt_field(&mut cursor)?.and_then(|b| String::from_utf8(b).ok());
    let html = read_opt_field(&mut cursor)?.and_then(|b| String::from_utf8(b).ok());
    let rtf = read_opt_field(&mut cursor)?;
    let image_bytes = read_opt_field(&mut cursor)?;
    let image_mime = read_opt_field(&mut cursor)?.and_then(|b| String::from_utf8(b).ok());
    let files_json = read_opt_field(&mut cursor)?;

    let advertised_formats: Vec<String> = match types_json {
        Some(b) => serde_json::from_slice(&b).unwrap_or_default(),
        None => Vec::new(),
    };
    let file_paths: Vec<PathBuf> = match files_json {
        Some(b) => serde_json::from_slice::<Vec<String>>(&b)
            .unwrap_or_default()
            .into_iter()
            .map(PathBuf::from)
            .collect(),
        None => Vec::new(),
    };

    let image = match (image_bytes, image_mime) {
        (Some(bytes), Some(mime_type)) if !bytes.is_empty() => Some(CapturedImage {
            bytes,
            mime_type,
            width: (image_width > 0).then_some(image_width),
            height: (image_height > 0).then_some(image_height),
        }),
        _ => None,
    };

    Ok(PasteboardSnapshot {
        before_change_count,
        after_change_count,
        torn_read,
        probe: ClipboardProbe {
            platform: Some(PlatformKind::MacOs),
            advertised_formats,
            win_can_include_in_history: None,
            android_is_sensitive: false,
            source_app_id,
            source_app_name,
        },
        plain_text,
        html,
        rtf,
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
    let origin = origin_tag.as_bytes();
    let (plain_ptr, plain_len) = match plain {
        Some(s) => (s.as_ptr(), s.len()),
        None => (std::ptr::null(), 0),
    };
    let (html_ptr, html_len) = match html {
        Some(s) => (s.as_ptr(), s.len()),
        None => (std::ptr::null(), 0),
    };
    let (rtf_ptr, rtf_len) = match rtf {
        Some(b) => (b.as_ptr(), b.len()),
        None => (std::ptr::null(), 0),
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

/// Atomically writes raw image bytes (PNG/JPEG/TIFF) to `NSPasteboard.general`
/// tagged with the `com.unisync.origin` self-write marker.
pub fn write_image_with_origin(
    origin_tag: &str,
    bytes: &[u8],
    mime_or_uti: &str,
) -> Result<i64, PlatformError> {
    if bytes.is_empty() {
        return Err(PlatformError::InvalidArgument(
            "image bytes must not be empty".into(),
        ));
    }
    let uti = mime_to_uti(mime_or_uti);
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
            "failed to write image item to NSPasteboard".into(),
        ));
    }
    Ok(change_count)
}

fn mime_to_uti(mime_or_uti: &str) -> &'static str {
    match mime_or_uti {
        "image/png" | "public.png" => "public.png",
        "image/jpeg" | "image/jpg" | "public.jpeg" => "public.jpeg",
        "image/tiff" | "public.tiff" => "public.tiff",
        _ => "public.png",
    }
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
    record
        .validate_file_paths()
        .map_err(PlatformError::InvalidArgument)?;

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
    if let Some(existing) = entry.staged_path.lock().expect("staged lock").as_ref() {
        if existing.exists() {
            return Ok(existing.clone());
        }
    }

    validate_relative_path(&entry.relative_path).map_err(PlatformError::InvalidArgument)?;

    let engine = entry.engine.upgrade().ok_or_else(|| {
        PlatformError::Pasteboard("UniSyncEngine has been shut down".into())
    })?;

    let item_id = entry.item_id;
    let blob_hash = entry.blob_hash;
    let expected_size = entry.expected_size;
    let preferred_peer = Some(entry.origin_device_id);
    let runtime = entry.runtime.clone();

    // Safely bridge sync NSPasteboardItemDataProvider callback into Tokio without panicking
    // even if invoked from a Tokio worker thread (e.g. during in-process reads/tests).
    let bytes = if tokio::runtime::Handle::try_current().is_ok() {
        let eng = engine.clone();
        std::thread::spawn(move || {
            runtime.block_on(async move {
                eng.pull_remote_blob(item_id, blob_hash, expected_size, preferred_peer)
                    .await
            })
        })
        .join()
        .map_err(|_| PlatformError::Pasteboard("lazy blob pull thread panicked".into()))??
    } else {
        runtime.block_on(async move {
            engine
                .pull_remote_blob(item_id, blob_hash, expected_size, preferred_peer)
                .await
        })?
    };

    // Belt-and-suspenders BLAKE3 verification before staging
    let actual_hash = *blake3::hash(&bytes).as_bytes();
    if actual_hash != entry.blob_hash {
        return Err(PlatformError::Pasteboard(format!(
            "BLAKE3 mismatch while staging {}: expected {}, got {}",
            entry.relative_path,
            hex::encode(entry.blob_hash),
            hex::encode(actual_hash)
        )));
    }

    let dest = entry
        .staging_root
        .join(entry.item_id.to_string())
        .join(&entry.relative_path);
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }

    let tmp_name = format!(
        ".{}.unisync_stage",
        dest.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".to_string())
    );
    let tmp_path = dest.with_file_name(tmp_name);
    fs::write(&tmp_path, &bytes)?;
    fs::rename(&tmp_path, &dest)?;

    *entry.staged_path.lock().expect("staged lock") = Some(dest.clone());
    info!(
        item_id = %entry.item_id,
        path = %dest.display(),
        bytes = bytes.len(),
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

    match record.primary_type {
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
                        rtf = Some(bytes.clone());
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
    }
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
    shutdown_tx: watch::Sender<bool>,
    poller_task: Option<JoinHandle<()>>,
    remote_task: Option<JoinHandle<()>>,
}

impl MacosClipboardService {
    /// Starts the 200 ms macOS `NSPasteboard` monitor and remote paste applier.
    pub fn start(engine: Arc<UniSyncEngine>) -> Result<Self, PlatformError> {
        Self::start_with_staging_root(engine, default_staging_root())
    }

    /// Starts the clipboard service with an explicit staging directory for lazy remote files.
    pub fn start_with_staging_root(
        engine: Arc<UniSyncEngine>,
        staging_root: PathBuf,
    ) -> Result<Self, PlatformError> {
        let (shutdown_tx, shutdown_rx_poll) = watch::channel(false);
        let shutdown_rx_remote = shutdown_tx.subscribe();

        let initial_change_count = current_change_count();
        let poll_engine = engine.clone();
        let poller_task = tokio::spawn(async move {
            run_pasteboard_poller(poll_engine, initial_change_count, shutdown_rx_poll).await;
        });

        let remote_engine = engine;
        let remote_task = tokio::spawn(async move {
            run_remote_paste_applier(remote_engine, staging_root, shutdown_rx_remote).await;
        });

        info!("MacosClipboardService started (200 ms changeCount poller + remote applier)");
        Ok(Self {
            shutdown_tx,
            poller_task: Some(poller_task),
            remote_task: Some(remote_task),
        })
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
    mut last_change_count: i64,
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
                let count = current_change_count();
                if count == last_change_count {
                    continue;
                }

                // Step 1: Probe metadata ONLY with torn-read verification before touching payload bytes
                let Some(probe_res) = probe_with_torn_read_retry().await else {
                    continue;
                };
                last_change_count = probe_res.after_change_count;

                // Block self-origin and password-manager/concealed pasteboards BEFORE reading bytes!
                let pre_decision = evaluate_capture_policy(
                    &probe_res.probe,
                    &PrivacyPolicyConfig::default_enabled(),
                );
                if let CaptureDecision::Ignore { reason } = pre_decision {
                    debug!(reason, change_count = last_change_count, "ignoring pasteboard change");
                    continue;
                }

                // Step 2: Read full multi-representation snapshot with torn-read verification
                let Some(snapshot) = read_snapshot_with_torn_read_retry().await else {
                    continue;
                };
                last_change_count = snapshot.after_change_count;

                // Re-verify policy in case changeCount moved between probe and snapshot
                let post_decision = evaluate_capture_policy(
                    &snapshot.probe,
                    &PrivacyPolicyConfig::default_enabled(),
                );
                if let CaptureDecision::Ignore { reason } = post_decision {
                    debug!(reason, change_count = last_change_count, "ignoring pasteboard snapshot");
                    continue;
                }

                dispatch_snapshot_to_engine(&engine, snapshot).await;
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
                warn!(error = %err, "pasteboard probe error");
                return None;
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
                warn!(error = %err, "pasteboard snapshot read error");
                return None;
            }
        }
    }
    None
}

async fn dispatch_snapshot_to_engine(engine: &Arc<UniSyncEngine>, snapshot: PasteboardSnapshot) {
    // 1. Local file URLs copied in Finder
    if !snapshot.file_paths.is_empty() {
        let existing_files: Vec<PathBuf> = snapshot
            .file_paths
            .into_iter()
            .filter(|p| p.is_file())
            .collect();
        if !existing_files.is_empty() {
            if let Err(err) = engine
                .capture_local_files(existing_files, &snapshot.probe)
                .await
            {
                warn!(error = %err, "failed to capture local files");
            }
            return;
        }
    }

    // 2. Raw image capture (screenshots / Copy Image, preserving 144 DPI HiDPI pixels)
    let has_text_like = snapshot
        .plain_text
        .as_deref()
        .map(|s| !s.is_empty())
        .unwrap_or(false)
        || snapshot.html.is_some()
        || snapshot.rtf.is_some();

    let prefer_image = match &snapshot.image {
        Some(img) => {
            !has_text_like
                || (snapshot.html.is_none()
                    && snapshot.rtf.is_none()
                    && img.mime_type != "image/tiff")
        }
        None => false,
    };

    if prefer_image {
        if let Some(img) = snapshot.image {
            if let Err(err) = engine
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
                warn!(error = %err, "failed to capture local image");
            }
            return;
        }
    }

    // 3. Multi-representation text / URL / HTML / RTF / Color
    if has_text_like {
        let plain = snapshot.plain_text.unwrap_or_default();
        if let Err(err) = engine
            .capture_local_text(plain, snapshot.html, snapshot.rtf, &snapshot.probe)
            .await
        {
            warn!(error = %err, "failed to capture local text");
        }
        return;
    }

    // 4. Fallback to TIFF image if no text was present
    if let Some(img) = snapshot.image {
        if let Err(err) = engine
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
            warn!(error = %err, "failed to capture fallback image");
        }
    }
}

async fn run_remote_paste_applier(
    engine: Arc<UniSyncEngine>,
    staging_root: PathBuf,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let mut events = engine.subscribe();
    loop {
        tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    break;
                }
            }
            ev = events.recv() => {
                match ev {
                    Ok(EngineEvent::RemotePasteReceived(record)) => {
                        if let Err(err) = write_record_to_pasteboard_with_staging(
                            &engine,
                            &record,
                            staging_root.clone(),
                        ).await {
                            warn!(
                                item_id = %record.id,
                                error = %err,
                                "failed to apply remote paste to NSPasteboard"
                            );
                        }
                    }
                    Ok(_) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                        warn!(skipped = n, "remote paste applier lagged behind engine events");
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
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
