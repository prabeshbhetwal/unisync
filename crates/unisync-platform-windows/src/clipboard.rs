use crate::cf_html::{build_cf_html, parse_cf_html};
use crate::media::{
    decode_and_normalize_captured_dib, decode_and_normalize_captured_image, encode_win32_rtf,
    prepare_text_write, prepare_windows_image_write, select_capture_kind, text_preempts_image,
    trim_rtf_nul_padding, CaptureSelection, CapturedImagePayload, PreparedTextWrite,
    PreparedWindowsImageWrite,
};
use crate::remote_policy::{
    evaluate_engine_remote_clipboard_policy, RemotePastePolicyDecision, WindowsRemoteRevisionState,
};
use crate::retry::{
    AttemptOutcome, NextRetryStep, WindowsRevisionTracker, DEFAULT_INITIAL_COALESCE,
    DEFAULT_MAX_SAME_REV_RETRIES,
};
use crate::PlatformError;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::mem::size_of;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::runtime::Handle;
use tokio::sync::{oneshot, Notify};
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};
use unisync_core::{
    evaluate_capture_policy, CaptureDecision, ClipboardProbe, EngineEvent, PrivacyPolicyConfig,
    SearchFilter, UniSyncEngine, ORIGIN_MARKER_WINDOWS,
};
use unisync_desktop_clipboard::{AutomaticClipboardSync, ClipboardSyncSession};
use unisync_protocol::{
    HlcTimestamp, PasteRecord, PasteType, PlatformKind, DEFAULT_LOCAL_REF_THRESHOLD_BYTES,
};
use uuid::Uuid;
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, GlobalFree, SetLastError, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows_sys::Win32::System::DataExchange::{
    AddClipboardFormatListener, CloseClipboard, EmptyClipboard, EnumClipboardFormats,
    GetClipboardData, GetClipboardFormatNameW, GetClipboardOwner, GetClipboardSequenceNumber,
    IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW,
    RemoveClipboardFormatListener, SetClipboardData,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE, GMEM_ZEROINIT,
};
use windows_sys::Win32::System::Ole::{CF_DIB, CF_DIBV5, CF_HDROP, CF_TIFF, CF_UNICODETEXT};
use windows_sys::Win32::System::RemoteDesktop::{
    WTSRegisterSessionNotification, WTSUnRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::Shell::{DragQueryFileW, DROPFILES, HDROP};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetWindowThreadProcessId, KillTimer, PostMessageW, PostQuitMessage, SetTimer,
    SetWindowLongPtrW, TranslateMessage, GWLP_WNDPROC, MSG, WM_APP, WM_CLIPBOARDUPDATE, WM_CLOSE,
    WM_DESTROYCLIPBOARD, WM_POWERBROADCAST, WM_RENDERALLFORMATS, WM_RENDERFORMAT, WM_TIMER,
    WM_WTSSESSION_CHANGE,
};

/// Custom posted message asking the hidden HWND thread to write an item to the OS clipboard.
const WM_UNISYNC_WRITE: u32 = WM_APP + 1;
/// Custom posted message asking the hidden HWND thread to shut down cleanly.
const WM_UNISYNC_STOP: u32 = WM_APP + 2;
const WM_UNISYNC_FILE_READY: u32 = WM_APP + 3;

const WATCHDOG_TIMER_ID: usize = 1;
const WATCHDOG_INTERVAL_MS: u32 = 2000;
/// Number of consecutive clipboard sequence changes caught only by the 2s watchdog (without an
/// intervening `WM_CLIPBOARDUPDATE`) before proactively re-registering `AddClipboardFormatListener`.
const WATCHDOG_RE_REGISTER_MISS_THRESHOLD: u32 = 3;
const MAX_CLIPBOARD_READ_BYTES: usize = 64 * 1024 * 1024;

// Win32 WTS / Power notification codes
const WTS_CONSOLE_CONNECT: usize = 0x1;
const WTS_REMOTE_CONNECT: usize = 0x3;
const WTS_REMOTE_DISCONNECT: usize = 0x4;
const WTS_SESSION_UNLOCK: usize = 0x8;
const PBT_APMRESUMESUSPEND: usize = 0x7;
const PBT_APMRESUMEAUTOMATIC: usize = 0x12;

fn lock_unpoisoned<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Cached registered clipboard format IDs.
struct RegisteredFormats {
    origin: u32,
    html: u32,
    rtf: u32,
    png: u32,
    jfif: u32,
    jpeg: u32,
    image_jpeg: u32,
    tiff_named: u32,
    image_tiff: u32,
    exclude_monitor: u32,
    viewer_ignore: u32,
    can_include_history: u32,
    can_upload_cloud: u32,
}

static FORMATS: OnceLock<RegisteredFormats> = OnceLock::new();

fn formats() -> &'static RegisteredFormats {
    FORMATS.get_or_init(|| RegisteredFormats {
        origin: register_format(ORIGIN_MARKER_WINDOWS),
        html: register_format("HTML Format"),
        rtf: register_format("Rich Text Format"),
        png: register_format("PNG"),
        jfif: register_format("JFIF"),
        jpeg: register_format("JPEG"),
        image_jpeg: register_format("image/jpeg"),
        tiff_named: register_format("TIFF"),
        image_tiff: register_format("image/tiff"),
        exclude_monitor: register_format("ExcludeClipboardContentFromMonitorProcessing"),
        viewer_ignore: register_format("Clipboard Viewer Ignore"),
        can_include_history: register_format("CanIncludeInClipboardHistory"),
        can_upload_cloud: register_format("CanUploadToCloudClipboard"),
    })
}

/// Format names applied to ephemeral OTP clipboard writes to prevent leakage into
/// Windows `Win+V` Clipboard History, Windows Cloud Clipboard, clipboard monitors, and echo loops.
pub const EPHEMERAL_OTP_PRIVACY_FORMATS: [&str; 4] = [
    ORIGIN_MARKER_WINDOWS,
    "CanIncludeInClipboardHistory",
    "CanUploadToCloudClipboard",
    "ExcludeClipboardContentFromMonitorProcessing",
];

fn encode_utf16_nul(text: &str) -> Vec<u8> {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    wide.iter().flat_map(|u| u.to_le_bytes()).collect()
}

/// Pure helper checking whether the current clipboard plain-text content matches `expected_code`
/// (ignoring surrounding whitespace, and never matching an empty expected code).
pub fn clipboard_text_matches_otp(current: Option<&str>, expected_code: &str) -> bool {
    let expected = expected_code.trim();
    if expected.is_empty() {
        return false;
    }
    current.is_some_and(|text| text.trim() == expected)
}

fn write_ephemeral_otp_markers(fmts: &RegisteredFormats) -> Result<(), PlatformError> {
    let zero_dword = 0u32.to_le_bytes();
    if fmts.can_include_history != 0 {
        set_global_bytes(fmts.can_include_history, &zero_dword)?;
    }
    if fmts.can_upload_cloud != 0 {
        set_global_bytes(fmts.can_upload_cloud, &zero_dword)?;
    }
    if fmts.exclude_monitor != 0 {
        set_global_bytes(fmts.exclude_monitor, &zero_dword)?;
    }
    Ok(())
}

/// Writes an ephemeral OTP code to the Windows clipboard as plain text (`CF_UNICODETEXT`) while
/// setting `CanIncludeInClipboardHistory = 0`, `CanUploadToCloudClipboard = 0`,
/// `ExcludeClipboardContentFromMonitorProcessing`, and `UniSyncOrigin` so `Ctrl+V` works
/// immediately without leaking the verification code into Windows `Win+V` history or causing
/// clipboard recapture echo loops.
pub fn write_otp_to_clipboard(code: &str) -> Result<(), String> {
    write_tracked_otp(None, code)
}

// CloseClipboard can synthesize formats and advance the sequence. Bind the
// post-close revision to an independent marker placed under OpenClipboard.
#[derive(Clone, Copy)]
struct OtpWrite {
    id: Option<u128>,
    marker: uuid::Uuid,
    sequence: u32,
}

static OTP_WRITE: Mutex<Option<OtpWrite>> = Mutex::new(None);

pub fn write_otp_item_to_clipboard(id: u128, code: &str) -> Result<(), String> {
    write_tracked_otp(Some(id), code)
}

fn write_tracked_otp(id: Option<u128>, code: &str) -> Result<(), String> {
    let clean = code.trim();
    if clean.is_empty() {
        return Err("OTP code must not be empty".into());
    }
    open_clipboard_with_retry(ptr::null_mut()).map_err(|e| e.to_string())?;
    let _guard = ClipboardCloseGuard;

    if unsafe { EmptyClipboard() } == 0 {
        return Err(PlatformError::Win32 {
            api: "EmptyClipboard",
            code: unsafe { GetLastError() },
        }
        .to_string());
    }

    let fmts = formats();
    let marker = uuid::Uuid::now_v7();
    set_global_bytes(fmts.origin, marker.as_bytes()).map_err(|e| e.to_string())?;
    write_ephemeral_otp_markers(fmts).map_err(|e| e.to_string())?;
    let bytes = encode_utf16_nul(clean);
    set_global_bytes(CF_UNICODETEXT as u32, &bytes).map_err(|e| e.to_string())?;
    *lock_unpoisoned(&OTP_WRITE) = Some(OtpWrite {
        id,
        marker,
        sequence: 0,
    });
    drop(_guard);
    let sequence = unsafe { GetClipboardSequenceNumber() };
    if let Some(saved) = lock_unpoisoned(&OTP_WRITE).as_mut() {
        if saved.marker == marker {
            saved.sequence = sequence;
        }
    }
    Ok(())
}

/// Checks whether the current Windows clipboard plain text still equals `code` (trimmed) and,
/// if so, clears the clipboard cleanly so expired or burned 2FA codes never linger.
/// Returns `Ok(true)` if cleared, `Ok(false)` if the user copied something else in the meantime.
pub fn clear_clipboard_if_matches(code: &str) -> Result<bool, String> {
    clear_tracked_otp(None, code)
}

pub fn clear_otp_item_if_matches(id: u128, code: &str) -> Result<bool, String> {
    clear_tracked_otp(Some(id), code)
}

fn clear_tracked_otp(id: Option<u128>, code: &str) -> Result<bool, String> {
    if code.trim().is_empty() {
        return Ok(false);
    }
    open_clipboard_with_retry(ptr::null_mut()).map_err(|e| e.to_string())?;
    let _guard = ClipboardCloseGuard;

    let Some(saved) = *lock_unpoisoned(&OTP_WRITE) else {
        return Ok(false);
    };
    let sequence = unsafe { GetClipboardSequenceNumber() };
    if saved.id != id
        || saved.sequence == 0
        || saved.sequence != sequence
        || !read_raw_format(formats().origin)
            .is_some_and(|bytes| bytes.starts_with(saved.marker.as_bytes()))
    {
        return Ok(false);
    }
    let current = match read_raw_format_outcome(CF_UNICODETEXT as u32) {
        RawReadOutcome::Bytes(raw) => decode_unicode_text_bytes(&raw),
        _ => None,
    };
    if !clipboard_text_matches_otp(current.as_deref(), code)
        || unsafe { GetClipboardSequenceNumber() } != sequence
    {
        return Ok(false);
    }
    if unsafe { EmptyClipboard() } == 0 {
        return Err(PlatformError::Win32 {
            api: "EmptyClipboard",
            code: unsafe { GetLastError() },
        }
        .to_string());
    }
    *lock_unpoisoned(&OTP_WRITE) = None;
    Ok(true)
}

fn register_format(name: &str) -> u32 {
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe { RegisterClipboardFormatW(wide.as_ptr()) }
}

/// Request queued to the hidden HWND owner thread to update the Windows OS clipboard.
#[derive(Debug, Clone)]
pub struct ClipboardWriteRequest {
    pub record: PasteRecord,
    pub plain_text_only: bool,
}

/// Guard metadata carried by passive remote writes so `apply_prepared_write_now` can verify
/// policy and local OS clipboard sequence atomically inside `OpenClipboard` before `EmptyClipboard`.
struct PassiveRemoteGuard {
    baseline_seq: u32,
    session: Arc<ClipboardSyncSession>,
}

/// Prepared write queued to the hidden HWND owner thread to update the Windows OS clipboard.
struct QueuedWrite {
    record: PasteRecord,
    plain_text_only: bool,
    prepared: PreparedClipboardWrite,
    passive_remote: Option<PassiveRemoteGuard>,
    explicit_generation: Option<u64>,
    completion: Option<oneshot::Sender<Result<(), PlatformError>>>,
}

/// Delayed CF_HDROP offer. The window thread only publishes staged paths.
#[derive(Debug)]
struct DelayedFileOffer {
    record: PasteRecord,
    staging_dir: PathBuf,
    is_passive_remote: bool,
    render: Mutex<DelayedFileRender>,
}

#[derive(Debug)]
enum DelayedFileRender {
    Pending,
    Downloading(tokio::task::AbortHandle),
    Ready(Vec<PathBuf>),
}

impl Drop for DelayedFileOffer {
    fn drop(&mut self) {
        if let DelayedFileRender::Downloading(task) = &*lock_unpoisoned(&self.render) {
            task.abort();
        }
    }
}

struct SharedHookState {
    engine: Arc<UniSyncEngine>,
    automatic_sync: AutomaticClipboardSync,
    hwnd: AtomicIsize,
    runtime: Handle,
    write_queue: Mutex<VecDeque<QueuedWrite>>,
    explicit_generation: AtomicU64,
    delayed_offer: Mutex<Option<Arc<DelayedFileOffer>>>,
    revision_tracker: Mutex<WindowsRevisionTracker>,
    remote_revision: Mutex<WindowsRemoteRevisionState>,
    observed_owner_app: Mutex<Option<(u32, Option<String>)>>,
    capture_wake: Arc<Notify>,
    stop_notify: Arc<Notify>,
    stop_flag: AtomicBool,
    listener_registered: AtomicBool,
    wts_registered: AtomicBool,
    watchdog_missed_updates: AtomicU32,
    staging_root: PathBuf,
}

/// Ensures an in-flight passive remote prepare task is aborted immediately if superseded or when
/// `remote_task` shuts down, preventing task leaks and stale clipboard writes.
struct AbortOnDrop(Option<JoinHandle<()>>);

impl AbortOnDrop {
    fn is_running(&self) -> bool {
        self.0.as_ref().is_some_and(|handle| !handle.is_finished())
    }

    fn clear(&mut self) {
        if let Some(prev) = self.0.take() {
            prev.abort();
        }
    }

    fn set(&mut self, handle: JoinHandle<()>) {
        self.clear();
        self.0 = Some(handle);
    }
}

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.clear();
    }
}

fn post_write_message(target_hwnd: isize, state: &SharedHookState) {
    if target_hwnd == 0 {
        return;
    }
    let ok = unsafe { PostMessageW(target_hwnd as HWND, WM_UNISYNC_WRITE, 0, 0) };
    if ok == 0 && !state.stop_flag.load(Ordering::Acquire) {
        warn!(
            error = unsafe { GetLastError() },
            "PostMessageW(WM_UNISYNC_WRITE) failed; watchdog timer will drain pending write queue"
        );
    }
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn seed_latest_local_hlc(engine: &UniSyncEngine, rev: &mut WindowsRemoteRevisionState) {
    let self_id = engine.device_id();
    let filter = SearchFilter {
        limit: 25,
        ..Default::default()
    };
    if let Ok(items) = engine.search(&filter) {
        for rec in items {
            if rec.origin_device_id == self_id {
                rev.note_local_capture(rec.updated_hlc);
                break;
            }
        }
    }
}

fn evaluate_engine_remote_policy(
    state: &SharedHookState,
    record: &PasteRecord,
) -> RemotePastePolicyDecision {
    evaluate_engine_remote_clipboard_policy(&state.engine, record)
}

fn check_passive_remote_accept(
    state: &SharedHookState,
    record: &PasteRecord,
) -> Result<u32, &'static str> {
    let baseline_seq = unsafe { GetClipboardSequenceNumber() };
    let has_origin = unsafe { IsClipboardFormatAvailable(formats().origin) != 0 };
    let (settled_seq, has_pending_or_in_flight) = {
        let tracker = lock_unpoisoned(&state.revision_tracker);
        (tracker.settled_seq(), tracker.has_pending_or_in_flight())
    };
    let check_res = {
        let rev = lock_unpoisoned(&state.remote_revision);
        rev.can_accept_remote_paste(
            baseline_seq,
            settled_seq,
            has_pending_or_in_flight,
            has_origin,
            record.updated_hlc,
        )
    };
    if let Err("newer_unprocessed_local_clipboard_sequence") = check_res {
        // Proactively wake capture for an unseen sequence (e.g. dropped WM_CLIPBOARDUPDATE
        // across sleep/RDP/UAC) so future remote pastes cannot stay wedged permanently.
        if let Some(session) = state.automatic_sync.session() {
            session.commit(|| observe_clipboard_update(state));
        }
    }
    check_res?;
    Ok(baseline_seq)
}

fn check_passive_remote_commit(
    state: &SharedHookState,
    baseline_seq: u32,
    record: &PasteRecord,
) -> Result<(), &'static str> {
    let current_seq = unsafe { GetClipboardSequenceNumber() };
    let has_pending_or_in_flight =
        lock_unpoisoned(&state.revision_tracker).has_pending_or_in_flight();
    let rev = lock_unpoisoned(&state.remote_revision);
    rev.can_commit_remote_paste(
        baseline_seq,
        current_seq,
        has_pending_or_in_flight,
        record.updated_hlc,
    )
}

struct HwndSlot {
    state: Arc<SharedHookState>,
    orig_wndproc: isize,
}

static HWND_REGISTRY: OnceLock<Mutex<HashMap<isize, HwndSlot>>> = OnceLock::new();

fn hwnd_registry() -> &'static Mutex<HashMap<isize, HwndSlot>> {
    HWND_REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lookup_hwnd_state(hwnd: HWND) -> Option<Arc<SharedHookState>> {
    lock_unpoisoned(hwnd_registry())
        .get(&(hwnd as isize))
        .map(|slot| slot.state.clone())
}

fn lookup_orig_wndproc(hwnd: HWND) -> isize {
    lock_unpoisoned(hwnd_registry())
        .get(&(hwnd as isize))
        .map(|slot| slot.orig_wndproc)
        .unwrap_or(0)
}

/// Pure event-driven Windows clipboard monitor & writer backed by a hidden `STATIC` HWND.
pub struct WindowsClipboardService {
    hwnd: isize,
    shared: Arc<SharedHookState>,
    thread: Option<std::thread::JoinHandle<()>>,
    capture_task: JoinHandle<()>,
    remote_task: JoinHandle<()>,
}

impl WindowsClipboardService {
    /// Starts the Win32 `AddClipboardFormatListener` message loop and subscribes to `engine`,
    /// enforcing the engine's live receiving-device clipboard download policy and local revision
    /// guards on all passive remote arrivals.
    pub fn start(engine: Arc<UniSyncEngine>, staging_root: PathBuf) -> Result<Self, PlatformError> {
        Self::start_with_automatic_sync(engine, staging_root, true)
    }

    pub fn start_with_automatic_sync(
        engine: Arc<UniSyncEngine>,
        staging_root: PathBuf,
        enabled: bool,
    ) -> Result<Self, PlatformError> {
        let initial_policy = engine.privacy_config();
        Self::start_with_policy(engine, staging_root, initial_policy, enabled)
    }

    pub fn start_with_policy(
        engine: Arc<UniSyncEngine>,
        staging_root: PathBuf,
        initial_policy: PrivacyPolicyConfig,
        enabled: bool,
    ) -> Result<Self, PlatformError> {
        std::fs::create_dir_all(&staging_root)?;
        engine.register_staging_root(&staging_root);
        engine.update_privacy_config(initial_policy);
        let runtime = Handle::current();
        let initial_seq = if enabled {
            unsafe { GetClipboardSequenceNumber() }
        } else {
            0
        };

        let mut initial_rev = WindowsRemoteRevisionState::new();
        seed_latest_local_hlc(&engine, &mut initial_rev);

        let shared = Arc::new(SharedHookState {
            engine: engine.clone(),
            automatic_sync: AutomaticClipboardSync::new(engine.clone(), enabled),
            hwnd: AtomicIsize::new(0),
            runtime: runtime.clone(),
            write_queue: Mutex::new(VecDeque::new()),
            explicit_generation: AtomicU64::new(0),
            delayed_offer: Mutex::new(None),
            revision_tracker: Mutex::new(WindowsRevisionTracker::new(
                initial_seq,
                DEFAULT_MAX_SAME_REV_RETRIES,
            )),
            remote_revision: Mutex::new(initial_rev),
            observed_owner_app: Mutex::new(None),
            capture_wake: Arc::new(Notify::new()),
            stop_notify: Arc::new(Notify::new()),
            stop_flag: AtomicBool::new(false),
            listener_registered: AtomicBool::new(false),
            wts_registered: AtomicBool::new(false),
            watchdog_missed_updates: AtomicU32::new(0),
            staging_root,
        });

        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<isize, PlatformError>>();
        let thread_shared = shared.clone();

        let thread = std::thread::Builder::new()
            .name("unisync-win32-clipboard".into())
            .spawn(move || {
                run_hwnd_loop(thread_shared, ready_tx);
            })?;

        let hwnd = ready_rx
            .recv()
            .map_err(|e| PlatformError::Other(format!("clipboard thread init failed: {e}")))??;

        // Single serialized capture worker (eliminates parallel capture tasks during Explorer bursts)
        let worker_shared = shared.clone();
        let capture_task = runtime.spawn(async move {
            run_capture_worker(worker_shared).await;
        });

        // Subscribe to incoming remote pastes and forward eligible items onto the HWND thread
        // ONLY after local sequence/revision checks and receiving-device policy checks pass.
        // Heavy async preparations (e.g. pulling multi-MB remote images) run in a single
        // latest-wins cancellable child task so the broadcast event pump NEVER stalls behind
        // slow transfers and newer OTPs/text/local captures immediately supersede stale downloads.
        let mut events = shared.automatic_sync.events();
        let sub_shared = shared.clone();
        let remote_task = runtime.spawn(async move {
            let mut active_prepare = AbortOnDrop(None);
            let mut in_flight_hlc: Option<HlcTimestamp> = None;

            while let Some((event, session)) = events.recv().await {
                if sub_shared.stop_flag.load(Ordering::Acquire) {
                    break;
                }
                match event {
                    EngineEvent::LocalPasteCaptured(local_rec) => {
                        lock_unpoisoned(&sub_shared.remote_revision)
                            .note_local_capture(local_rec.updated_hlc);
                        if active_prepare.is_running()
                            && in_flight_hlc.is_some_and(|pending| local_rec.updated_hlc > pending)
                        {
                            active_prepare.clear();
                            in_flight_hlc = None;
                        }
                    }
                    EngineEvent::RemotePasteReceived(record) => {
                        if !session.is_active() {
                            continue;
                        }
                        // Automatic OTP clipboard writes are consolidated in the Desktop OTP
                        // worker (which enforces `auto_copy`, `work_safe`, suppression, expiry,
                        // and Paste Stack guards). Never write replicated OTP items from the
                        // generic passive `RemotePasteReceived` handler.
                        if record.otp_info.is_some() {
                            debug!(
                                item_id = %record.id,
                                "skipped passive Windows remote OTP write; handled by dedicated OTP worker"
                            );
                            continue;
                        }
                        if active_prepare.is_running()
                            && in_flight_hlc.is_some_and(|pending| record.updated_hlc < pending)
                        {
                            debug!(
                                item_id = %record.id,
                                "skipped out-of-order older remote Windows paste while newer paste is preparing"
                            );
                            continue;
                        }
                        // 1. Local sequence/revision check FIRST (before any size-gate text
                        //    collection, image blob pull, or file staging).
                        let baseline_seq = match check_passive_remote_accept(&sub_shared, &record) {
                            Ok(seq) => seq,
                            Err(reason) => {
                                debug!(
                                    item_id = %record.id,
                                    reason,
                                    "skipped automatic remote Windows paste due to newer local clipboard revision"
                                );
                                continue;
                            }
                        };

                        // Apply a file clip's independent text when attachment downloads are disallowed.
                        let record = if evaluate_engine_remote_policy(&sub_shared, &record).should_apply() {
                            record
                        } else {
                            let Some(text) = unisync_desktop_clipboard::file_clipboard_text_fallback(&record)
                                .filter(|text| evaluate_engine_remote_policy(&sub_shared, text).should_apply())
                            else {
                                continue;
                            };
                            text
                        };

                        // 3. Prepare asynchronously without blocking `events.recv()`, superseding
                        //    any older in-flight passive remote prepare cleanly.
                        let prep_shared = sub_shared.clone();
                        let prep_hlc = record.updated_hlc;
                        let prep_task = sub_shared.runtime.spawn(async move {
                            let Some((record, prepared)) = session
                                .while_active(async {
                                    let prepared = prepare_clipboard_write_async(
                                        &prep_shared, &record, false, true, true,
                                    )
                                    .await;
                                    if prepared.is_err() {
                                        if let Some(text) =
                                            unisync_desktop_clipboard::file_clipboard_text_fallback(&record)
                                                .filter(|text| evaluate_engine_remote_policy(&prep_shared, text).should_apply())
                                        {
                                            let prepared = prepare_clipboard_write_async(
                                                &prep_shared, &text, false, true, true,
                                            )
                                            .await;
                                            return (text, prepared);
                                        }
                                    }
                                    (record, prepared)
                                })
                                .await
                            else {
                                return;
                            };
                            match prepared {
                                Ok(prepared) => {
                                    if prep_shared.stop_flag.load(Ordering::Acquire) {
                                        return;
                                    }
                                    if !evaluate_engine_remote_policy(&prep_shared, &record)
                                        .should_apply()
                                    {
                                        debug!(
                                            item_id = %record.id,
                                            "dropped prepared remote Windows paste after policy changed"
                                        );
                                        return;
                                    }
                                    if let Err(reason) = check_passive_remote_commit(
                                        &prep_shared,
                                        baseline_seq,
                                        &record,
                                    ) {
                                        debug!(
                                            item_id = %record.id,
                                            reason,
                                            "dropped prepared remote Windows paste before queueing due to newer local revision"
                                        );
                                        return;
                                    }
                                    lock_unpoisoned(&prep_shared.write_queue).push_back(
                                        QueuedWrite {
                                            record,
                                            plain_text_only: false,
                                            prepared,
                                            passive_remote: Some(PassiveRemoteGuard {
                                                baseline_seq,
                                                session,
                                            }),
                                            explicit_generation: None,
                                            completion: None,
                                        },
                                    );
                                    let target_hwnd = prep_shared.hwnd.load(Ordering::Acquire);
                                    post_write_message(target_hwnd, &prep_shared);
                                }
                                Err(e) => {
                                    warn!("failed preparing remote item for Windows clipboard: {e}");
                                }
                            }
                        });
                        active_prepare.set(prep_task);
                        in_flight_hlc = Some(prep_hlc);
                    }
                    _ => {}
                }
            }
        });

        info!("WindowsClipboardService started (event-driven WM_CLIPBOARDUPDATE + WTS/power recovery)");
        Ok(Self {
            hwnd,
            shared,
            thread: Some(thread),
            capture_task,
            remote_task,
        })
    }

    /// Updates the live privacy policy enforced BEFORE opening or reading clipboard payloads.
    pub fn set_privacy_policy(&self, policy: PrivacyPolicyConfig) {
        self.shared.engine.update_privacy_config(policy);
    }

    pub fn set_automatic_sync(&self, enabled: bool) {
        let state = &self.shared;
        state.automatic_sync.set_enabled(enabled, || {
            let seq = unsafe { GetClipboardSequenceNumber() };
            let mut tracker = lock_unpoisoned(&state.revision_tracker);
            let mut remote_revision = lock_unpoisoned(&state.remote_revision);
            if tracker.committed_seq() != Some(seq)
                && unsafe { IsClipboardFormatAvailable(formats().origin) } == 0
            {
                remote_revision.note_ignored_local_change(now_unix_ms());
            }
            *tracker = WindowsRevisionTracker::new(seq, DEFAULT_MAX_SAME_REV_RETRIES);
            seed_latest_local_hlc(&state.engine, &mut remote_revision);
        });
    }

    /// Writes any history record to the Windows clipboard asynchronously (carrying `UniSyncOrigin`
    /// so UniSync never recaptures its own write). Passive/fire-and-forget callers keep using this;
    /// explicit UI Copy / Auto-paste should use [`Self::enqueue_write_and_wait`] or
    /// [`Self::write_record_and_wait`] to receive real fetch/decode/clipboard completion status.
    pub fn write_record(&self, record: PasteRecord, plain_text_only: bool) {
        self.enqueue_write_inner(record, plain_text_only, true, None, None);
    }

    /// Enqueues an explicit clipboard write (e.g. desktop `paste_item` / `copy_value`), eagerly
    /// staging file bundles and pulling/validating remote images off the HWND thread BEFORE
    /// touching the OS clipboard. The returned `oneshot::Receiver` resolves only after the Win32
    /// clipboard write closes (or immediately with the fetch/decode/Win32 error).
    pub fn enqueue_write_and_wait(
        &self,
        record: PasteRecord,
        plain_text_only: bool,
    ) -> oneshot::Receiver<Result<(), PlatformError>> {
        self.enqueue_write_and_wait_with_queue_signal(record, plain_text_only, None)
    }

    /// Optionally signals when preparation has finished and the write is entering the HWND queue.
    /// If preparation fails, the completion carries the error and the queue signal is dropped.
    pub fn enqueue_write_and_wait_with_queue_signal(
        &self,
        record: PasteRecord,
        plain_text_only: bool,
        queued: Option<oneshot::Sender<tokio::time::Instant>>,
    ) -> oneshot::Receiver<Result<(), PlatformError>> {
        let (tx, rx) = oneshot::channel();
        self.enqueue_write_inner(record, plain_text_only, true, Some(tx), queued);
        rx
    }

    /// Async convenience wrapper around [`Self::enqueue_write_and_wait`].
    pub async fn write_record_and_wait(
        &self,
        record: PasteRecord,
        plain_text_only: bool,
    ) -> Result<(), PlatformError> {
        self.enqueue_write_and_wait(record, plain_text_only)
            .await
            .map_err(|_| PlatformError::Other("Windows clipboard service stopped".into()))?
    }

    /// Returns true if the given Win32 clipboard sequence number has already been handled or is
    /// currently in flight in the monitor.
    pub fn is_sequence_handled(&self, seq: u32) -> bool {
        lock_unpoisoned(&self.shared.revision_tracker).is_handled_or_in_flight(seq)
    }

    /// Marks `seq` as captured so the background listener skips redundant recapture
    /// without misclassifying a manual local capture as a self-write.
    pub fn mark_sequence_captured(&self, seq: u32) {
        lock_unpoisoned(&self.shared.revision_tracker).complete_revision(seq, seq);
    }

    pub fn staging_root(&self) -> &Path {
        &self.shared.staging_root
    }

    fn enqueue_write_inner(
        &self,
        record: PasteRecord,
        plain_text_only: bool,
        eager_files: bool,
        completion: Option<oneshot::Sender<Result<(), PlatformError>>>,
        queued: Option<oneshot::Sender<tokio::time::Instant>>,
    ) {
        let shared = self.shared.clone();
        let explicit_generation = shared.explicit_generation.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        self.shared.runtime.spawn(async move {
            if shared.stop_flag.load(Ordering::Relaxed) {
                if let Some(tx) = completion {
                    let _ = tx.send(Err(PlatformError::Other(
                        "Windows clipboard service stopped".into(),
                    )));
                }
                return;
            }
            match prepare_clipboard_write_async(
                &shared,
                &record,
                plain_text_only,
                eager_files,
                false,
            )
            .await
            {
                Ok(prepared) => {
                    let target_hwnd = shared.hwnd.load(Ordering::Acquire);
                    if shared.stop_flag.load(Ordering::Relaxed) || target_hwnd == 0 {
                        if let Some(tx) = completion {
                            let _ = tx.send(Err(PlatformError::Other(
                                "Windows clipboard service stopped".into(),
                            )));
                        }
                        return;
                    }
                    {
                        let mut queue = lock_unpoisoned(&shared.write_queue);
                        if let Some(queued) = queued {
                            let _ = queued.send(tokio::time::Instant::now());
                        }
                        queue.push_back(QueuedWrite {
                            record,
                            plain_text_only,
                            prepared,
                            passive_remote: None,
                            explicit_generation: Some(explicit_generation),
                            completion,
                        });
                    }
                    post_write_message(target_hwnd, &shared);
                }
                Err(err) => {
                    warn!("failed preparing item for Windows clipboard: {err}");
                    if let Some(tx) = completion {
                        let _ = tx.send(Err(err));
                    }
                }
            }
        });
    }

    fn shutdown_inner(&mut self) {
        self.remote_task.abort();
        self.capture_task.abort();
        self.shared.stop_flag.store(true, Ordering::SeqCst);
        self.shared.stop_notify.notify_waiters();
        self.shared.capture_wake.notify_waiters();
        // Only post WM_UNISYNC_STOP if the HWND thread is still alive (prevents double-posting
        // to a destroyed/recycled HWND when `stop(self)` is followed by `Drop`).
        if let Some(handle) = self.thread.take() {
            if self.hwnd != 0 {
                let posted = unsafe { PostMessageW(self.hwnd as HWND, WM_UNISYNC_STOP, 0, 0) };
                if posted == 0 {
                    debug!(
                        error = unsafe { GetLastError() },
                        "PostMessageW(WM_UNISYNC_STOP) failed; watchdog timer/exit path will stop HWND thread"
                    );
                }
                self.hwnd = 0;
            }
            let _ = handle.join();
        }
    }

    pub fn stop(mut self) {
        self.shutdown_inner();
    }
}

impl Drop for WindowsClipboardService {
    fn drop(&mut self) {
        self.shutdown_inner();
    }
}

fn run_hwnd_loop(
    shared: Arc<SharedHookState>,
    ready_tx: std::sync::mpsc::Sender<Result<isize, PlatformError>>,
) {
    let class_name: Vec<u16> = "STATIC".encode_utf16().chain(std::iter::once(0)).collect();
    let title: Vec<u16> = "UniSyncClipboardSink"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    let hinstance = unsafe { GetModuleHandleW(ptr::null()) };
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            title.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            hinstance,
            ptr::null(),
        )
    };
    if hwnd.is_null() {
        let _ = ready_tx.send(Err(PlatformError::Win32 {
            api: "CreateWindowExW",
            code: unsafe { GetLastError() },
        }));
        return;
    }

    // Register per-HWND state before subclassing so callbacks never see an uninitialized slot
    lock_unpoisoned(hwnd_registry()).insert(
        hwnd as isize,
        HwndSlot {
            state: shared.clone(),
            orig_wndproc: 0,
        },
    );

    // Subclass the hidden top-level STATIC HWND (not HWND_MESSAGE, so WM_POWERBROADCAST and
    // WM_WTSSESSION_CHANGE broadcasts are delivered reliably alongside WM_CLIPBOARDUPDATE and
    // WM_RENDERFORMAT even when Tauri's main window is hidden/closed to tray).
    unsafe {
        SetLastError(0);
    }
    let orig =
        unsafe { SetWindowLongPtrW(hwnd, GWLP_WNDPROC, clipboard_wndproc as *const () as isize) };
    if orig == 0 {
        let err = unsafe { GetLastError() };
        if err != 0 {
            lock_unpoisoned(hwnd_registry()).remove(&(hwnd as isize));
            unsafe { DestroyWindow(hwnd) };
            let _ = ready_tx.send(Err(PlatformError::Win32 {
                api: "SetWindowLongPtrW",
                code: err,
            }));
            return;
        }
    }
    if let Some(slot) = lock_unpoisoned(hwnd_registry()).get_mut(&(hwnd as isize)) {
        slot.orig_wndproc = orig;
    }

    let added = unsafe { AddClipboardFormatListener(hwnd) };
    if added == 0 {
        let err = unsafe { GetLastError() };
        lock_unpoisoned(hwnd_registry()).remove(&(hwnd as isize));
        unsafe { DestroyWindow(hwnd) };
        let _ = ready_tx.send(Err(PlatformError::Win32 {
            api: "AddClipboardFormatListener",
            code: err,
        }));
        return;
    }
    shared.listener_registered.store(true, Ordering::Release);

    // Best-effort session lock/unlock/RDP notifications + 2s sequence watchdog so missed
    // WM_CLIPBOARDUPDATE events across sleep, UAC, or RDP never wedge clipboard sync.
    let wts_registered = unsafe { WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) != 0 };
    shared
        .wts_registered
        .store(wts_registered, Ordering::Release);
    let timer_id = unsafe { SetTimer(hwnd, WATCHDOG_TIMER_ID, WATCHDOG_INTERVAL_MS, None) };
    if timer_id == 0 {
        warn!(
            error = unsafe { GetLastError() },
            "SetTimer failed for Windows clipboard watchdog"
        );
    }

    shared.hwnd.store(hwnd as isize, Ordering::Release);
    let _ = ready_tx.send(Ok(hwnd as isize));

    let mut msg: MSG = unsafe { std::mem::zeroed() };
    while !shared.stop_flag.load(Ordering::Acquire) {
        let rc = unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) };
        if rc == 0 {
            break;
        }
        if rc == -1 {
            let err = unsafe { GetLastError() };
            warn!(
                error = err,
                "GetMessageW returned -1 in Windows clipboard listener loop; exiting pump"
            );
            break;
        }
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    shared.hwnd.store(0, Ordering::Release);
    unsafe {
        KillTimer(hwnd, WATCHDOG_TIMER_ID);
        if shared.wts_registered.swap(false, Ordering::AcqRel) {
            WTSUnRegisterSessionNotification(hwnd);
        }
        if shared.listener_registered.swap(false, Ordering::AcqRel) {
            RemoveClipboardFormatListener(hwnd);
        }
        DestroyWindow(hwnd);
    }
    lock_unpoisoned(hwnd_registry()).remove(&(hwnd as isize));
    // Fail any queued completions cleanly on shutdown
    let mut queue = lock_unpoisoned(&shared.write_queue);
    while let Some(item) = queue.pop_front() {
        if let Some(tx) = item.completion {
            let _ = tx.send(Err(PlatformError::Other(
                "Windows clipboard service stopped".into(),
            )));
        }
    }
}

unsafe fn recover_clipboard_listener(hwnd: HWND, state: &Arc<SharedHookState>, reason: &str) {
    let _ = RemoveClipboardFormatListener(hwnd);
    let ok = AddClipboardFormatListener(hwnd) != 0;
    state.listener_registered.store(ok, Ordering::Release);
    state.watchdog_missed_updates.store(0, Ordering::Relaxed);
    if ok {
        debug!(reason, readded = true, "refreshed Windows clipboard listener");
    } else {
        warn!(
            reason,
            error = GetLastError(),
            "AddClipboardFormatListener re-registration failed; watchdog timer will retry"
        );
    }
    reconcile_clipboard_sequence(state);
}

unsafe fn run_watchdog_tick(hwnd: HWND, state: &Arc<SharedHookState>) {
    if state.stop_flag.load(Ordering::Acquire) {
        PostQuitMessage(0);
        return;
    }

    // Retry clipboard format listener registration if a previous session/power recovery failed.
    if !state.listener_registered.load(Ordering::Acquire) {
        let _ = RemoveClipboardFormatListener(hwnd);
        if AddClipboardFormatListener(hwnd) != 0 {
            state.listener_registered.store(true, Ordering::Release);
            state.watchdog_missed_updates.store(0, Ordering::Relaxed);
            info!("restored Windows clipboard format listener via watchdog retry");
        } else {
            debug!(
                error = GetLastError(),
                "watchdog retry of AddClipboardFormatListener still pending"
            );
        }
    }

    // Retry WTS session notification registration if TermService was not ready at early boot.
    if !state.wts_registered.load(Ordering::Acquire)
        && WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) != 0
    {
        state.wts_registered.store(true, Ordering::Release);
        debug!("registered WTS session notifications via watchdog retry");
    }

    // Drain any queued clipboard writes in case a PostMessageW(WM_UNISYNC_WRITE) was dropped.
    if !lock_unpoisoned(&state.write_queue).is_empty() {
        drain_write_queue(hwnd, state);
    }
    publish_ready_delayed_files(hwnd, state);

    if reconcile_clipboard_sequence(state) && state.listener_registered.load(Ordering::Acquire) {
        let misses = state
            .watchdog_missed_updates
            .fetch_add(1, Ordering::Relaxed)
            .saturating_add(1);
        if misses >= WATCHDOG_RE_REGISTER_MISS_THRESHOLD {
            recover_clipboard_listener(hwnd, state, "watchdog_missed_updates");
        }
    }
}

fn reconcile_clipboard_sequence(state: &Arc<SharedHookState>) -> bool {
    if state.stop_flag.load(Ordering::Acquire) {
        return false;
    }
    let Some(session) = state.automatic_sync.session() else {
        return false;
    };
    let seq = unsafe { GetClipboardSequenceNumber() };
    let needs_check = {
        let tracker = lock_unpoisoned(&state.revision_tracker);
        !tracker.has_pending_or_in_flight() && !tracker.is_settled(seq)
    };
    if needs_check {
        return session.commit(|| observe_clipboard_update(state)).is_some();
    }
    false
}

unsafe extern "system" fn clipboard_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CLIPBOARDUPDATE => {
            if let Some(state) = lookup_hwnd_state(hwnd) {
                state.watchdog_missed_updates.store(0, Ordering::Relaxed);
                handle_clipboard_update(&state);
            }
            return 0;
        }
        WM_CLOSE => {
            // Never allow external WM_CLOSE broadcasts to destroy our hidden background
            // clipboard listener while the service is still active.
            if let Some(state) = lookup_hwnd_state(hwnd) {
                if !state.stop_flag.load(Ordering::Acquire) {
                    debug!("ignored external WM_CLOSE on hidden Windows clipboard sink");
                    return 0;
                }
            }
        }
        WM_DESTROYCLIPBOARD => {
            if let Some(state) = lookup_hwnd_state(hwnd) {
                *lock_unpoisoned(&state.delayed_offer) = None;
            }
            return 0;
        }
        WM_WTSSESSION_CHANGE => {
            if matches!(
                wparam,
                WTS_SESSION_UNLOCK
                    | WTS_CONSOLE_CONNECT
                    | WTS_REMOTE_CONNECT
                    | WTS_REMOTE_DISCONNECT
            ) {
                if let Some(state) = lookup_hwnd_state(hwnd) {
                    recover_clipboard_listener(hwnd, &state, "wts_session_change");
                }
            }
            return 0;
        }
        WM_POWERBROADCAST => {
            if matches!(wparam, PBT_APMRESUMESUSPEND | PBT_APMRESUMEAUTOMATIC) {
                if let Some(state) = lookup_hwnd_state(hwnd) {
                    recover_clipboard_listener(hwnd, &state, "power_resume");
                }
            }
            return 1;
        }
        WM_TIMER => {
            if wparam == WATCHDOG_TIMER_ID {
                if let Some(state) = lookup_hwnd_state(hwnd) {
                    run_watchdog_tick(hwnd, &state);
                }
            }
            return 0;
        }
        WM_UNISYNC_WRITE => {
            if let Some(state) = lookup_hwnd_state(hwnd) {
                drain_write_queue(hwnd, &state);
            }
            return 0;
        }
        WM_UNISYNC_FILE_READY | WM_RENDERALLFORMATS => {
            if let Some(state) = lookup_hwnd_state(hwnd) {
                publish_ready_delayed_files(hwnd, &state);
            }
            return 0;
        }
        WM_RENDERFORMAT => {
            if wparam as u32 == CF_HDROP as u32 {
                if let Some(state) = lookup_hwnd_state(hwnd) {
                    fulfill_delayed_hdrop(&state, true);
                }
            }
            return 0;
        }
        WM_UNISYNC_STOP => {
            PostQuitMessage(0);
            return 0;
        }
        _ => {}
    }

    let orig = lookup_orig_wndproc(hwnd);
    if orig != 0 {
        let proc_fn: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT =
            std::mem::transmute(orig);
        CallWindowProcW(Some(proc_fn), hwnd, msg, wparam, lparam)
    } else {
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

/// Opens the Win32 clipboard with bounded exponential backoff to survive contention
/// with Office/Chrome/Electron apps locking the clipboard.
fn open_clipboard_with_retry(hwnd: HWND) -> Result<(), PlatformError> {
    open_clipboard_with_retry_budget(hwnd, Duration::from_millis(1000))
}

fn open_clipboard_with_retry_budget(hwnd: HWND, budget: Duration) -> Result<(), PlatformError> {
    let deadline = Instant::now() + budget;
    let mut wait_ms = 15u64;
    loop {
        if unsafe { OpenClipboard(hwnd) } != 0 {
            return Ok(());
        }
        let now = Instant::now();
        if now >= deadline {
            return Err(PlatformError::ClipboardContention);
        }
        let remaining = deadline.saturating_duration_since(now);
        std::thread::sleep(Duration::from_millis(wait_ms).min(remaining));
        wait_ms = (wait_ms * 2).min(200);
    }
}

fn handle_clipboard_update(state: &Arc<SharedHookState>) {
    let Some(session) = state.automatic_sync.session() else {
        return;
    };
    session.commit(|| observe_clipboard_update(state));
}

fn observe_clipboard_update(state: &SharedHookState) {
    let seq_before = unsafe { GetClipboardSequenceNumber() };
    let owner_hwnd = unsafe { GetClipboardOwner() };
    let fmts = formats();

    // Fast pre-open origin marker check (re-verify seq to prevent TOCTOU race with outbound writes)
    if unsafe { IsClipboardFormatAvailable(fmts.origin) } != 0
        && unsafe { GetClipboardSequenceNumber() } == seq_before
    {
        lock_unpoisoned(&state.revision_tracker).mark_self_write(seq_before);
        debug!("ignored clipboard update carrying UniSyncOrigin marker");
        return;
    }

    // Never open/read clipboard payloads while capture is paused, but advance the revision
    // watermark + note ignored local change so remote paste guards never wedge.
    if !state.engine.privacy_config().capture_enabled {
        lock_unpoisoned(&state.remote_revision).note_ignored_local_change(now_unix_ms());
        lock_unpoisoned(&state.revision_tracker).complete_revision(seq_before, seq_before);
        debug!("skipped Windows clipboard capture because capture is paused");
        return;
    }

    // Resolve clipboard owner synchronously at WM_CLIPBOARDUPDATE time before Alt-Tab can shift focus.
    let owner_name = resolve_owner_app_name(owner_hwnd);
    *lock_unpoisoned(&state.observed_owner_app) = Some((seq_before, owner_name));

    let should_wake = lock_unpoisoned(&state.revision_tracker).queue_update(seq_before);
    if should_wake {
        state.capture_wake.notify_one();
    }
}

async fn run_capture_worker(state: Arc<SharedHookState>) {
    let fmts = formats();
    loop {
        if state.stop_flag.load(Ordering::Relaxed) {
            break;
        }
        let Some(session) = state.automatic_sync.session() else {
            state.capture_wake.notified().await;
            continue;
        };
        let next_seq =
            session.commit(|| lock_unpoisoned(&state.revision_tracker).take_pending());
        let Some(Some(mut target_seq)) = next_seq else {
            state.capture_wake.notified().await;
            continue;
        };

        let mut attempt = 0u32;
        let mut delay = DEFAULT_INITIAL_COALESCE;
        let mut source_app_name = take_observed_owner(&state, target_seq);

        loop {
            if session
                .while_active(tokio::time::sleep(delay))
                .await
                .is_none()
            {
                break;
            }
            if state.stop_flag.load(Ordering::Relaxed) {
                return;
            }

            let current_seq = unsafe { GetClipboardSequenceNumber() };
            if current_seq != target_seq {
                let Some(next) = session.commit(|| {
                    lock_unpoisoned(&state.revision_tracker).finish_attempt(
                        target_seq,
                        attempt,
                        AttemptOutcome::Superseded {
                            observed_seq: current_seq,
                        },
                    )
                }) else {
                    break;
                };
                match next {
                    NextRetryStep::FollowRevision { seq, delay: d } => {
                        target_seq = seq;
                        attempt = 0;
                        delay = d;
                        source_app_name = take_observed_owner(&state, seq);
                        continue;
                    }
                    _ => break,
                }
            }

            // Re-verify sequence number after IsClipboardFormatAvailable to eliminate TOCTOU race.
            if unsafe { IsClipboardFormatAvailable(fmts.origin) } != 0
                && unsafe { GetClipboardSequenceNumber() } == target_seq
            {
                session.commit(|| {
                    lock_unpoisoned(&state.revision_tracker).mark_self_write(target_seq)
                });
                debug!("ignored coalesced clipboard update carrying UniSyncOrigin marker");
                break;
            }

            let policy = state.engine.privacy_config();
            if !policy.capture_enabled {
                session.commit(|| {
                    if unsafe { IsClipboardFormatAvailable(fmts.origin) } == 0 {
                        lock_unpoisoned(&state.remote_revision)
                            .note_ignored_local_change(now_unix_ms());
                    }
                    lock_unpoisoned(&state.revision_tracker)
                        .complete_revision(target_seq, target_seq);
                });
                break;
            }

            let app_clone = source_app_name.clone();
            let read_session = session.clone();
            let read = tokio::task::spawn_blocking(move || {
                read_clipboard_snapshot(target_seq, app_clone, &policy, &read_session)
            });
            let Some(read_result) = session.while_active(read).await else {
                break;
            };

            match read_result {
                Ok(SnapshotReadResult::Captured {
                    snapshot,
                    final_seq,
                }) => {
                    if !session.is_active() {
                        break;
                    }
                    if let Some(captured) =
                        dispatch_captured_snapshot(&state.engine, *snapshot).await
                    {
                        lock_unpoisoned(&state.remote_revision)
                            .note_local_capture(captured.updated_hlc);
                    } else if unsafe { IsClipboardFormatAvailable(fmts.origin) } == 0 {
                        // Engine ignored/rejected this local change (e.g. excluded app or limit);
                        // note it so older remote pastes cannot clobber it.
                        lock_unpoisoned(&state.remote_revision)
                            .note_ignored_local_change(now_unix_ms());
                    }
                    session.commit(|| {
                        lock_unpoisoned(&state.revision_tracker)
                            .complete_revision(target_seq, final_seq)
                    });
                    break;
                }
                Ok(SnapshotReadResult::IgnoredOrEmpty { final_seq }) => {
                    session.commit(|| {
                        if unsafe { IsClipboardFormatAvailable(fmts.origin) } == 0 {
                            lock_unpoisoned(&state.remote_revision)
                                .note_ignored_local_change(now_unix_ms());
                        }
                        lock_unpoisoned(&state.revision_tracker)
                            .complete_revision(target_seq, final_seq);
                    });
                    break;
                }
                Ok(SnapshotReadResult::TransientContention) | Err(_) => {
                    let Some(next) = session.commit(|| {
                        lock_unpoisoned(&state.revision_tracker).finish_attempt(
                            target_seq,
                            attempt,
                            AttemptOutcome::TransientContention,
                        )
                    }) else {
                        break;
                    };
                    match next {
                        NextRetryStep::RetrySameRevision {
                            seq,
                            next_attempt,
                            delay: d,
                        } => {
                            debug!(
                                seq,
                                attempt = next_attempt,
                                delay_ms = d.as_millis() as u64,
                                "retrying same Windows clipboard revision after transient contention"
                            );
                            target_seq = seq;
                            attempt = next_attempt;
                            delay = d;
                        }
                        NextRetryStep::FollowRevision { seq, delay: d } => {
                            debug!(
                                previous_seq = target_seq,
                                next_seq = seq,
                                "fast-forwarding contended Windows clipboard capture to newer pending revision"
                            );
                            target_seq = seq;
                            attempt = 0;
                            delay = d;
                            source_app_name = take_observed_owner(&state, seq);
                        }
                        NextRetryStep::Exhausted => {
                            if unsafe { IsClipboardFormatAvailable(fmts.origin) } == 0 {
                                lock_unpoisoned(&state.remote_revision)
                                    .note_ignored_local_change(now_unix_ms());
                            }
                            warn!(
                                seq = target_seq,
                                attempts = attempt + 1,
                                "exhausted same-revision clipboard contention retries"
                            );
                            break;
                        }
                        NextRetryStep::Done => break,
                    }
                }
                Ok(SnapshotReadResult::TornRead { observed_seq }) => {
                    let Some(next) = session.commit(|| {
                        lock_unpoisoned(&state.revision_tracker).finish_attempt(
                            target_seq,
                            attempt,
                            AttemptOutcome::Superseded { observed_seq },
                        )
                    }) else {
                        break;
                    };
                    match next {
                        NextRetryStep::FollowRevision { seq, delay: d } => {
                            target_seq = seq;
                            attempt = 0;
                            delay = d;
                            source_app_name = take_observed_owner(&state, seq);
                        }
                        _ => break,
                    }
                }
            }
        }
    }
}

fn take_observed_owner(state: &SharedHookState, seq: u32) -> Option<String> {
    let cached = lock_unpoisoned(&state.observed_owner_app).clone();
    if let Some((observed_seq, name)) = cached {
        if observed_seq == seq {
            return name;
        }
    }
    resolve_owner_app_name(unsafe { GetClipboardOwner() })
}

async fn dispatch_captured_snapshot(
    engine: &Arc<UniSyncEngine>,
    mut snap: CapturedSnapshot,
) -> Option<PasteRecord> {
    let selection = select_capture_kind(
        !snap.files.is_empty(),
        snap.image.as_ref().map(|i| i.mime_type.as_str()),
        snap.text.as_deref(),
        snap.html.as_deref(),
        snap.rtf.is_some(),
    );

    match selection {
        CaptureSelection::Files => match engine.capture_local_files(snap.files, &snap.probe).await {
            Ok(rec) => rec,
            Err(err) => {
                warn!("Windows file clipboard capture failed: {err}");
                None
            }
        },
        CaptureSelection::Image => {
            if let Some(img) = snap.image {
                match engine
                    .capture_local_image(
                        img.bytes,
                        img.mime_type,
                        img.width,
                        img.height,
                        None,
                        &snap.probe,
                    )
                    .await
                {
                    Ok(rec) => rec,
                    Err(err) => {
                        warn!("Windows image clipboard capture failed: {err}");
                        None
                    }
                }
            } else {
                None
            }
        }
        CaptureSelection::RichText => {
            let text = snap.text.unwrap_or_default();
            unisync_desktop_clipboard::fit_rich_text_to_capture_limit(
                &text,
                &mut snap.html,
                &mut snap.rtf,
            );
            match engine
                .capture_local_text(text, snap.html, snap.rtf, &snap.probe)
                .await
            {
                Ok(rec) => rec,
                Err(err) => {
                    warn!("Windows text clipboard capture failed: {err}");
                    None
                }
            }
        }
        CaptureSelection::Empty => None,
    }
}

enum SnapshotReadResult {
    Captured {
        snapshot: Box<CapturedSnapshot>,
        final_seq: u32,
    },
    IgnoredOrEmpty {
        final_seq: u32,
    },
    TransientContention,
    TornRead {
        observed_seq: u32,
    },
}

struct CapturedSnapshot {
    probe: ClipboardProbe,
    text: Option<String>,
    html: Option<String>,
    rtf: Option<Vec<u8>>,
    image: Option<CapturedImagePayload>,
    files: Vec<PathBuf>,
}

/// Deduplicates `CF_HDROP` paths case-insensitively on Windows and retains only existing entries.
pub fn normalize_hdrop_paths(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(paths.len());
    for path in paths {
        if !path.exists() {
            continue;
        }
        let resolved = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        let raw = resolved.to_string_lossy();
        let stripped = if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
            format!(r"\\{unc}")
        } else if let Some(local) = raw.strip_prefix(r"\\?\") {
            local.to_string()
        } else {
            raw.into_owned()
        };
        let key = stripped.replace('/', "\\").to_lowercase();
        if seen.insert(key) {
            out.push(path);
        }
    }
    out
}

enum RawReadOutcome {
    NotAvailable,
    NullHandle,
    TooLarge,
    Empty,
    Bytes(Vec<u8>),
}

fn read_clipboard_snapshot(
    expected_seq: u32,
    cached_owner_name: Option<String>,
    policy: &PrivacyPolicyConfig,
    session: &ClipboardSyncSession,
) -> SnapshotReadResult {
    if !session.is_active() {
        return SnapshotReadResult::TransientContention;
    }
    if !policy.capture_enabled {
        return SnapshotReadResult::IgnoredOrEmpty {
            final_seq: unsafe { GetClipboardSequenceNumber() },
        };
    }
    // Pass NULL to OpenClipboard for read-only snapshots on blocking pool threads so we never
    // associate the listener's HWND across threads or touch a destroyed HWND during shutdown.
    if open_clipboard_with_retry_budget(ptr::null_mut(), Duration::from_millis(120)).is_err() {
        return SnapshotReadResult::TransientContention;
    }
    let _guard = ClipboardCloseGuard;
    if !session.is_active() {
        return SnapshotReadResult::TransientContention;
    }
    // Re-check clipboard sequence immediately after acquiring OpenClipboard so a newer copy
    // that landed during retry/scheduling never inherits stale `cached_owner_name` attribution.
    let seq_at_open = unsafe { GetClipboardSequenceNumber() };
    if seq_at_open != expected_seq {
        debug!(
            expected_seq,
            seq_at_open,
            "clipboard sequence changed before OpenClipboard; following newer revision"
        );
        return SnapshotReadResult::TornRead {
            observed_seq: seq_at_open,
        };
    }
    let owner_before = unsafe { GetClipboardOwner() };
    let source_app_name = resolve_owner_app_name(owner_before).or(cached_owner_name);

    let fmts = formats();
    let mut advertised = Vec::new();
    let mut win_can_include = None;
    let mut has_hdrop_format = false;

    let mut fmt = 0u32;
    loop {
        fmt = unsafe { EnumClipboardFormats(fmt) };
        if fmt == 0 {
            break;
        }
        if fmt == CF_HDROP as u32 {
            has_hdrop_format = true;
        }

        if fmt == fmts.origin {
            advertised.push(ORIGIN_MARKER_WINDOWS.to_string());
        } else if fmt == fmts.exclude_monitor {
            advertised.push("ExcludeClipboardContentFromMonitorProcessing".to_string());
        } else if fmt == fmts.viewer_ignore {
            advertised.push("Clipboard Viewer Ignore".to_string());
        } else if fmt == fmts.can_include_history {
            win_can_include = read_dword_format(fmts.can_include_history).or(Some(0));
        } else if fmt == fmts.can_upload_cloud {
            record_cloud_clipboard_policy(&mut advertised, read_dword_format(fmt));
        } else if let Some(name) = get_format_name(fmt) {
            advertised.push(name);
        }
    }

    let probe = ClipboardProbe {
        platform: Some(PlatformKind::Windows),
        advertised_formats: advertised,
        win_can_include_in_history: win_can_include,
        android_is_sensitive: false,
        source_app_id: source_app_name.clone(),
        source_app_name,
    };

    // Fail closed if the user configured excluded apps and we cannot read owner attribution
    // (e.g. elevated UAC password manager where OpenProcess fails with ERROR_ACCESS_DENIED).
    let has_app_exclusions =
        !policy.excluded_app_substrings.is_empty() || !policy.excluded_app_ids.is_empty();
    if has_app_exclusions
        && !owner_before.is_null()
        && probe.source_app_name.is_none()
        && probe.source_app_id.is_none()
    {
        debug!("skipped Windows clipboard capture because owner attribution is unavailable with excluded apps configured");
        return SnapshotReadResult::IgnoredOrEmpty {
            final_seq: unsafe { GetClipboardSequenceNumber() },
        };
    }

    // Evaluate FULL privacy policy (origin, password managers, excluded apps, pause)
    // strictly BEFORE calling GetClipboardData on any payload format!
    if matches!(
        evaluate_capture_policy(&probe, policy),
        CaptureDecision::Ignore { .. }
    ) {
        return SnapshotReadResult::IgnoredOrEmpty {
            final_seq: unsafe { GetClipboardSequenceNumber() },
        };
    }

    // 1. Files (CF_HDROP): when CF_HDROP is advertised, read ONLY CF_HDROP so we never
    //    trigger extra OLE delayed renders on companion formats or fall back to filenames/icons.
    if has_hdrop_format {
        let (raw_files, saw_null) = read_hdrop_files_with_status();
        let seq_after = unsafe { GetClipboardSequenceNumber() };
        let owner_after = unsafe { GetClipboardOwner() };
        if seq_after != expected_seq && owner_after != owner_before {
            debug!("discarded torn CF_HDROP snapshot ({expected_seq} -> {seq_after})");
            return SnapshotReadResult::TornRead {
                observed_seq: seq_after,
            };
        }
        if raw_files.is_empty() {
            return if saw_null {
                SnapshotReadResult::TransientContention
            } else {
                SnapshotReadResult::IgnoredOrEmpty {
                    final_seq: seq_after,
                }
            };
        }
        drop(_guard);
        let files = normalize_hdrop_paths(raw_files);
        let current_seq = unsafe { GetClipboardSequenceNumber() };
        if current_seq != seq_after {
            return SnapshotReadResult::TornRead {
                observed_seq: current_seq,
            };
        }
        if files.is_empty() {
            return SnapshotReadResult::IgnoredOrEmpty {
                final_seq: seq_after,
            };
        }
        return SnapshotReadResult::Captured {
            snapshot: Box::new(CapturedSnapshot {
                probe,
                text: None,
                html: None,
                rtf: None,
                image: None,
                files,
            }),
            final_seq: seq_after,
        };
    }

    // Copy raw text before closing the clipboard so delayed companion images
    // never render when rich text already represents the selection.
    let text = read_raw_format_outcome(CF_UNICODETEXT as u32);
    let html = read_raw_format_outcome(fmts.html);
    let rtf = read_raw_format_outcome(fmts.rtf);
    let mut seq_after = unsafe { GetClipboardSequenceNumber() };
    if seq_after != expected_seq && unsafe { GetClipboardOwner() } != owner_before {
        return SnapshotReadResult::TornRead { observed_seq: seq_after };
    }
    drop(_guard);

    let mut saw_null_handle = matches!(text, RawReadOutcome::NullHandle)
        || matches!(html, RawReadOutcome::NullHandle)
        || matches!(rtf, RawReadOutcome::NullHandle);
    let text = match text {
        RawReadOutcome::Bytes(raw) => decode_unicode_text_bytes(&raw),
        _ => None,
    };
    let html = match html {
        RawReadOutcome::Bytes(raw) => parse_cf_html(&raw),
        _ => None,
    };
    let rtf = match rtf {
        RawReadOutcome::Bytes(raw) => trim_rtf_nul_padding(raw),
        _ => None,
    };
    let image = if text_preempts_image(text.as_deref(), html.as_deref(), rtf.is_some()) {
        None
    } else {
        match read_best_image(fmts, &mut seq_after, &mut saw_null_handle) {
            Ok(image) => image,
            Err(outcome) => return outcome,
        }
    };
    let current_seq = unsafe { GetClipboardSequenceNumber() };
    if current_seq != seq_after {
        return SnapshotReadResult::TornRead { observed_seq: current_seq };
    }

    if image.is_none() && text.is_none() && html.is_none() && rtf.is_none() {
        // Only treat as transient contention when an advertised format genuinely returned a NULL
        // handle (delayed render busy/failed); empty strings or unparseable payloads settle immediately.
        return if saw_null_handle {
            SnapshotReadResult::TransientContention
        } else {
            SnapshotReadResult::IgnoredOrEmpty {
                final_seq: seq_after,
            }
        };
    }

    SnapshotReadResult::Captured {
        snapshot: Box::new(CapturedSnapshot {
            probe,
            text,
            html,
            rtf,
            image,
            files: Vec::new(),
        }),
        final_seq: seq_after,
    }
}

fn read_best_image(
    fmts: &RegisteredFormats,
    expected_seq: &mut u32,
    saw_null: &mut bool,
) -> Result<Option<CapturedImagePayload>, SnapshotReadResult> {
    let candidates = [
        (fmts.png, false),
        (fmts.jfif, false),
        (fmts.jpeg, false),
        (fmts.image_jpeg, false),
        (CF_TIFF as u32, false),
        (fmts.tiff_named, false),
        (fmts.image_tiff, false),
        (CF_DIBV5 as u32, true),
        (CF_DIB as u32, true),
    ];
    for (format, is_dib) in candidates {
        if format == 0 || unsafe { IsClipboardFormatAvailable(format) } == 0 {
            continue;
        }
        if open_clipboard_with_retry_budget(ptr::null_mut(), Duration::from_millis(120)).is_err() {
            return Err(SnapshotReadResult::TransientContention);
        }
        let guard = ClipboardCloseGuard;
        let observed_seq = unsafe { GetClipboardSequenceNumber() };
        if observed_seq != *expected_seq {
            return Err(SnapshotReadResult::TornRead { observed_seq });
        }
        let owner = unsafe { GetClipboardOwner() };
        let raw = read_raw_format_outcome(format);
        *expected_seq = unsafe { GetClipboardSequenceNumber() };
        if *expected_seq != observed_seq && unsafe { GetClipboardOwner() } != owner {
            return Err(SnapshotReadResult::TornRead { observed_seq: *expected_seq });
        }
        drop(guard);

        match raw {
            RawReadOutcome::Bytes(raw) => {
                let decoded = if is_dib {
                    decode_and_normalize_captured_dib(&raw)
                } else {
                    decode_and_normalize_captured_image(&raw)
                };
                if decoded.is_some() {
                    return Ok(decoded);
                }
            }
            RawReadOutcome::NullHandle => *saw_null = true,
            _ => {}
        }
    }
    Ok(None)
}

struct ClipboardCloseGuard;
impl Drop for ClipboardCloseGuard {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
        }
    }
}

fn get_format_name(fmt: u32) -> Option<String> {
    let mut buf = [0u16; 256];
    let len = unsafe { GetClipboardFormatNameW(fmt, buf.as_mut_ptr(), buf.len() as i32) };
    if len <= 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&buf[..len as usize]))
}

fn read_raw_format_outcome(fmt: u32) -> RawReadOutcome {
    if unsafe { IsClipboardFormatAvailable(fmt) } == 0 {
        return RawReadOutcome::NotAvailable;
    }
    let handle = unsafe { GetClipboardData(fmt) };
    if handle.is_null() {
        return RawReadOutcome::NullHandle;
    }
    let size = unsafe { GlobalSize(handle) };
    if size == 0 {
        return RawReadOutcome::Empty;
    }
    if size > MAX_CLIPBOARD_READ_BYTES {
        warn!(
            fmt,
            size_bytes = size,
            limit = MAX_CLIPBOARD_READ_BYTES,
            "skipped oversized Windows clipboard format to prevent OOM"
        );
        return RawReadOutcome::TooLarge;
    }
    let ptr = unsafe { GlobalLock(handle) };
    if ptr.is_null() {
        return RawReadOutcome::NullHandle;
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, size).to_vec() };
    unsafe {
        GlobalUnlock(handle);
    }
    RawReadOutcome::Bytes(bytes)
}

fn read_raw_format(fmt: u32) -> Option<Vec<u8>> {
    match read_raw_format_outcome(fmt) {
        RawReadOutcome::Bytes(b) => Some(b),
        _ => None,
    }
}

fn record_cloud_clipboard_policy(advertised: &mut Vec<String>, may_upload: Option<u32>) {
    if may_upload.unwrap_or(0) == 0 {
        advertised.push("CanUploadToCloudClipboard".into());
    }
}

fn read_dword_format(fmt: u32) -> Option<u32> {
    let bytes = read_raw_format(fmt)?;
    if bytes.len() < 4 {
        return None;
    }
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn decode_unicode_text_bytes(raw: &[u8]) -> Option<String> {
    if raw.len() < 2 {
        return None;
    }
    let u16s: Vec<u16> = raw
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .take_while(|&ch| ch != 0)
        .collect();
    if u16s.is_empty() {
        return None;
    }
    Some(String::from_utf16_lossy(&u16s))
}

#[cfg(test)]
fn read_unicode_text() -> Option<String> {
    let raw = read_raw_format(CF_UNICODETEXT as u32)?;
    decode_unicode_text_bytes(&raw)
}

fn read_hdrop_files_with_status() -> (Vec<PathBuf>, bool) {
    if unsafe { IsClipboardFormatAvailable(CF_HDROP as u32) } == 0 {
        return (Vec::new(), false);
    }
    let handle = unsafe { GetClipboardData(CF_HDROP as u32) };
    if handle.is_null() {
        return (Vec::new(), true);
    }
    let hdrop = handle as HDROP;
    let count = unsafe { DragQueryFileW(hdrop, u32::MAX, ptr::null_mut(), 0) };
    let mut paths = Vec::with_capacity(count as usize);
    for i in 0..count {
        let len = unsafe { DragQueryFileW(hdrop, i, ptr::null_mut(), 0) };
        if len == 0 {
            continue;
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        let written = unsafe { DragQueryFileW(hdrop, i, buf.as_mut_ptr(), buf.len() as u32) };
        if written > 0 {
            let os = OsString::from_wide(&buf[..written as usize]);
            paths.push(PathBuf::from(os));
        }
    }
    (paths, false)
}

#[cfg(test)]
fn read_hdrop_files() -> Vec<PathBuf> {
    read_hdrop_files_with_status().0
}

fn resolve_owner_app_name(owner: HWND) -> Option<String> {
    if owner.is_null() {
        return None;
    }
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(owner, &mut pid);
    }
    if pid == 0 {
        return None;
    }
    let proc_handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if proc_handle.is_null() {
        return None;
    }
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(proc_handle, 0, buf.as_mut_ptr(), &mut len) };
    unsafe {
        CloseHandle(proc_handle);
    }
    if ok == 0 || len == 0 {
        return None;
    }
    let path_str = String::from_utf16_lossy(&buf[..len as usize]);
    Path::new(&path_str)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
}

// -----------------------------------------------------------------------------
// Outbound Writes & Delayed CF_HDROP Lazy File Provisioning
// -----------------------------------------------------------------------------

fn drain_write_queue(hwnd: HWND, state: &SharedHookState) {
    loop {
        let Some(req) = lock_unpoisoned(&state.write_queue).pop_front() else {
            break;
        };
        let QueuedWrite {
            record,
            plain_text_only,
            prepared,
            passive_remote,
            explicit_generation,
            completion,
        } = req;
        if completion.as_ref().is_some_and(oneshot::Sender::is_closed) {
            continue;
        }
        if explicit_generation.is_some_and(|generation| {
            generation != state.explicit_generation.load(Ordering::Acquire)
        }) {
            if let Some(tx) = completion {
                let _ = tx.send(Err(PlatformError::Other("A newer clipboard copy superseded this request".into())));
            }
            continue;
        }
        let res = apply_prepared_write_now(
            hwnd,
            state,
            &record,
            plain_text_only,
            prepared,
            passive_remote,
            completion.as_ref(),
        );
        if let Err(ref e) = res {
            warn!("failed writing remote/history item to Windows clipboard: {e}");
        }
        if let Some(tx) = completion {
            let _ = tx.send(res);
        }
    }
}

enum PreparedClipboardWrite {
    DelayedFile(Box<DelayedFileOffer>),
    EagerFiles(Vec<PathBuf>),
    AutomaticFiles(unisync_desktop_clipboard::AutomaticStagedFiles),
    Image(PreparedWindowsImageWrite),
    Text(PreparedTextWrite),
}

fn needs_text_blob_hydration(record: &PasteRecord, plain_text_only: bool) -> bool {
    record.representations.iter().any(|rep| {
        matches!(
            rep.rep_type,
            PasteType::Text | PasteType::Url | PasteType::Color | PasteType::Html | PasteType::Rtf
        ) && rep.blob_ref.is_some()
            && !(plain_text_only && matches!(rep.rep_type, PasteType::Html | PasteType::Rtf))
    })
}

/// Whether an acknowledged write may need blob hydration or file staging before clipboard dispatch.
pub fn write_needs_blob_preparation(record: &PasteRecord, plain_text_only: bool) -> bool {
    if !plain_text_only {
        match record.primary_type {
            PasteType::File => return true,
            PasteType::Image => {
                return record
                    .representations
                    .iter()
                    .find(|rep| rep.rep_type == PasteType::Image)
                    .is_some_and(|rep| {
                        rep.blob_ref.as_ref().is_some_and(|blob| {
                            rep.inline_data.is_none()
                                || blob.total_size_bytes > DEFAULT_LOCAL_REF_THRESHOLD_BYTES
                        })
                    });
            }
            _ => {}
        }
    }
    needs_text_blob_hydration(record, plain_text_only)
}

/// Fetches/stages any remote blob and validates/decodes image or rich-text payloads BEFORE
/// acquiring `OpenClipboard` or calling `EmptyClipboard()`, guaranteeing zero destructive
/// replacement on fetch or decode failure.
async fn prepare_clipboard_write_async(
    state: &SharedHookState,
    rec: &PasteRecord,
    plain_text_only: bool,
    eager_files: bool,
    is_passive_remote: bool,
) -> Result<PreparedClipboardWrite, PlatformError> {
    if is_passive_remote && !evaluate_engine_remote_policy(state, rec).should_apply() {
        return Err(PlatformError::Other(
            "remote clipboard policy forbids automatic download/apply".into(),
        ));
    }

    let file_image = UniSyncEngine::large_image_file(rec);
    let rec = file_image.as_ref().unwrap_or(rec);
    // Automatic clipboard sync and acknowledged Copy/Paste stage files before publishing CF_HDROP.
    if !plain_text_only && rec.primary_type == PasteType::File {
        if !rec.representations.iter().any(|rep| rep.blob_ref.is_some()) {
            return Err(PlatformError::Other(format!(
                "file record {} has no BlobRef",
                rec.id
            )));
        }
        let staging_dir = state.staging_root.join(rec.id.to_string());
        if eager_files {
            if is_passive_remote {
                let files = unisync_desktop_clipboard::stage_automatic_clipboard_files(
                    &state.engine, rec, &state.staging_root,
                )
                .await?;
                return Ok(PreparedClipboardWrite::AutomaticFiles(files));
            }
            let paths = state.engine.stage_file_bundle(rec, &staging_dir).await?;
            if paths.is_empty() {
                return Err(PlatformError::Other(format!(
                    "file record {} produced no staged paths",
                    rec.id
                )));
            }
            return Ok(PreparedClipboardWrite::EagerFiles(paths));
        }
        return Ok(PreparedClipboardWrite::DelayedFile(Box::new(
            DelayedFileOffer {
                record: rec.clone(),
                staging_dir,
                is_passive_remote,
                render: Mutex::new(DelayedFileRender::Pending),
            },
        )));
    }

    // Image record: fetch bytes and decode/transcode to MIME-correct formats BEFORE touching clipboard.
    if !plain_text_only && rec.primary_type == PasteType::Image {
        let img_rep = rec
            .representations
            .iter()
            .find(|r| r.rep_type == PasteType::Image)
            .ok_or_else(|| {
                PlatformError::Other(format!(
                    "image record {} missing image representation",
                    rec.id
                ))
            })?;

        let raw_bytes = if let Some(inline) = &img_rep.inline_data {
            inline.clone()
        } else if let Some(bref) = &img_rep.blob_ref {
            state
                .engine
                .pull_remote_blob(
                    rec.id,
                    bref.blob_hash,
                    bref.total_size_bytes,
                    Some(rec.origin_device_id),
                )
                .await?
        } else {
            return Err(PlatformError::Other(format!(
                "image record {} has neither inline_data nor blob_ref",
                rec.id
            )));
        };

        let mime = img_rep.mime_type.clone();
        let prepared = tokio::task::spawn_blocking(move || {
            prepare_windows_image_write(&raw_bytes, &mime)
        })
        .await
        .map_err(|e| PlatformError::Other(format!("image preparation task failed: {e}")))?
        .map_err(PlatformError::Other)?;
        return Ok(PreparedClipboardWrite::Image(prepared));
    }

    // Plain text / HTML / RTF multi-representation write (hydrating any >64 KiB spilled blobs,
    // including plain text that also carries an 8 KiB inline preview alongside `blob_ref`).
    let text_write = if needs_text_blob_hydration(rec, plain_text_only) {
        let hydrated =
            unisync_desktop_clipboard::hydrate_clipboard_text(&state.engine, rec, plain_text_only)
                .await?;
        prepare_text_write(&hydrated, plain_text_only).map_err(PlatformError::Other)?
    } else {
        prepare_text_write(rec, plain_text_only).map_err(PlatformError::Other)?
    };
    Ok(PreparedClipboardWrite::Text(text_write))
}

fn apply_prepared_write_now(
    hwnd: HWND,
    state: &SharedHookState,
    record: &PasteRecord,
    plain_text_only: bool,
    prepared: PreparedClipboardWrite,
    passive_remote: Option<PassiveRemoteGuard>,
    completion: Option<&oneshot::Sender<Result<(), PlatformError>>>,
) -> Result<(), PlatformError> {
    if let Some(guard) = &passive_remote {
        if !guard.session.is_active() {
            return Ok(());
        }
        if let RemotePastePolicyDecision::HistoryOnly { reason } =
            evaluate_engine_remote_policy(state, record)
        {
            debug!(
                item_id = %record.id,
                reason,
                "aborted passive Windows clipboard write before OpenClipboard due to policy"
            );
            return Ok(());
        }
        if let Err(reason) = check_passive_remote_commit(state, guard.baseline_seq, record) {
            debug!(
                item_id = %record.id,
                reason,
                "aborted passive Windows clipboard write before OpenClipboard due to newer local revision"
            );
            return Ok(());
        }
    }

    open_clipboard_with_retry(hwnd)?;
    let clipboard = ClipboardCloseGuard;
    let write = || {
        // The waiter can time out while OpenClipboard is being retried.
        if completion.is_some_and(oneshot::Sender::is_closed) {
            return Ok(());
        }
        let marker = Uuid::now_v7();
        let complete = write_to_open_clipboard(
            state,
            record,
            prepared,
            passive_remote.is_some(),
            marker,
        )?;
        drop(clipboard);
        if passive_remote.is_none() {
            lock_unpoisoned(&state.remote_revision).note_explicit_write();
        }
        let sequence = read_our_clipboard_sequence(hwnd, marker);
        if let Some(sequence) = sequence {
            lock_unpoisoned(&state.revision_tracker).mark_self_write(sequence);
        }
        if passive_remote.is_some() && record.otp_info.is_none() {
            lock_unpoisoned(&state.remote_revision)
                .note_remote_applied(record.updated_hlc, sequence);
        }
        if complete {
            state.engine.note_clipboard_materialized(record, plain_text_only);
        }
        Ok(())
    };
    let Some(guard) = &passive_remote else {
        return write();
    };

    // Holding the OS clipboard here prevents a local copy between this check and EmptyClipboard.
    guard.session.commit(|| {
        if let RemotePastePolicyDecision::HistoryOnly { reason } = evaluate_engine_remote_policy(state, record) {
            debug!(item_id = %record.id, reason, "aborted passive Windows clipboard write after policy changed");
            return Ok(());
        }
        if let Err(reason) = check_passive_remote_commit(state, guard.baseline_seq, record) {
            debug!(item_id = %record.id, reason, "aborted passive Windows clipboard write due to newer local revision");
            return Ok(());
        }
        write()
    }).unwrap_or(Ok(()))
}

fn read_our_clipboard_sequence(hwnd: HWND, marker: Uuid) -> Option<u32> {
    open_clipboard_with_retry_budget(hwnd, Duration::from_millis(150)).ok()?;
    let _guard = ClipboardCloseGuard;
    let bytes = read_raw_format(formats().origin)?;
    bytes.starts_with(marker.as_bytes())
        .then(|| unsafe { GetClipboardSequenceNumber() })
        .filter(|sequence| *sequence != 0)
}

fn write_to_open_clipboard(
    state: &SharedHookState,
    record: &PasteRecord,
    prepared: PreparedClipboardWrite,
    is_passive_remote: bool,
    marker: Uuid,
) -> Result<bool, PlatformError> {
    if is_passive_remote && record.otp_info.is_some() {
        debug!(
            item_id = %record.id,
            "skipped passive Windows clipboard OTP write before EmptyClipboard"
        );
        return Ok(false);
    }

    if unsafe { EmptyClipboard() } == 0 {
        return Err(PlatformError::Win32 {
            api: "EmptyClipboard",
            code: unsafe { GetLastError() },
        });
    }

    let fmts = formats();
    // Always tag UniSync's write with `UniSyncOrigin` so WM_CLIPBOARDUPDATE ignores our own write!
    set_global_bytes(fmts.origin, marker.as_bytes())?;
    // For ephemeral OTP records, always add Windows non-history / non-cloud / exclude-monitor markers.
    if record.otp_info.is_some() {
        write_ephemeral_otp_markers(fmts)?;
    }

    let delayed = matches!(prepared, PreparedClipboardWrite::DelayedFile(_));
    match prepared {
        PreparedClipboardWrite::DelayedFile(offer) => {
            *lock_unpoisoned(&state.delayed_offer) = Some(Arc::from(offer));
            // Passing NULL activates Win32 delayed rendering -> Windows sends WM_RENDERFORMAT on paste!
            unsafe {
                SetLastError(0);
                let _ = SetClipboardData(CF_HDROP as u32, ptr::null_mut());
                let err = GetLastError();
                if err != 0 {
                    *lock_unpoisoned(&state.delayed_offer) = None;
                    return Err(PlatformError::Win32 {
                        api: "SetClipboardData(CF_HDROP, NULL)",
                        code: err,
                    });
                }
            }
        }
        PreparedClipboardWrite::AutomaticFiles(files) => {
            *lock_unpoisoned(&state.delayed_offer) = None;
            set_hdrop_paths(files.paths())?;
            files.mark_published();
        }
        PreparedClipboardWrite::EagerFiles(paths) => {
            *lock_unpoisoned(&state.delayed_offer) = None;
            set_hdrop_paths(&paths)?;
        }
        PreparedClipboardWrite::Image(img) => {
            *lock_unpoisoned(&state.delayed_offer) = None;
            set_global_bytes(fmts.png, &img.png_bytes)?;
            set_global_bytes(CF_DIBV5 as u32, &img.dibv5_bytes)?;
            set_global_bytes(CF_DIB as u32, &img.dib_bytes)?;
            if let Some(jpeg) = &img.jpeg_bytes {
                if fmts.jfif != 0 {
                    let _ = set_global_bytes(fmts.jfif, jpeg);
                }
                if fmts.image_jpeg != 0 {
                    let _ = set_global_bytes(fmts.image_jpeg, jpeg);
                }
            }
            if let Some(tiff) = &img.tiff_bytes {
                let _ = set_global_bytes(CF_TIFF as u32, tiff);
            }
        }
        PreparedClipboardWrite::Text(txt) => {
            *lock_unpoisoned(&state.delayed_offer) = None;
            let mut wrote_any = false;
            let mut first_err: Option<PlatformError> = None;

            if let Some(plain) = &txt.plain {
                let wide: Vec<u16> = plain.encode_utf16().chain(std::iter::once(0)).collect();
                let bytes: Vec<u8> = wide.iter().flat_map(|u| u.to_le_bytes()).collect();
                set_global_bytes(CF_UNICODETEXT as u32, &bytes)?;
                wrote_any = true;
            }
            if let Some(html) = &txt.html {
                let cf = build_cf_html(html);
                match set_global_bytes(fmts.html, &cf) {
                    Ok(()) => wrote_any = true,
                    Err(e) => {
                        if first_err.is_none() {
                            first_err = Some(e);
                        }
                    }
                }
            }
            if let Some(rtf) = &txt.rtf {
                let encoded = encode_win32_rtf(rtf);
                match set_global_bytes(fmts.rtf, &encoded) {
                    Ok(()) => wrote_any = true,
                    Err(e) => {
                        if first_err.is_none() {
                            first_err = Some(e);
                        }
                    }
                }
            }
            if !wrote_any {
                return Err(first_err.unwrap_or_else(|| {
                    PlatformError::Other("no clipboard text format was written".into())
                }));
            }
        }
    }

    Ok(!delayed)
}

/// Publishes completed files while the hidden window still owns the clipboard.
fn publish_ready_delayed_files(hwnd: HWND, state: &Arc<SharedHookState>) {
    let offer = lock_unpoisoned(&state.delayed_offer).clone();
    if state.stop_flag.load(Ordering::Acquire)
        || !offer.is_some_and(|offer| matches!(*lock_unpoisoned(&offer.render), DelayedFileRender::Ready(_)))
        || unsafe { GetClipboardOwner() } != hwnd
        || unsafe { OpenClipboard(hwnd) } == 0
    {
        return;
    }
    let _guard = ClipboardCloseGuard;
    if unsafe { GetClipboardOwner() } == hwnd {
        fulfill_delayed_hdrop(state, false);
    }
}

fn fulfill_delayed_hdrop(state: &Arc<SharedHookState>, start_download: bool) {
    if state.stop_flag.load(Ordering::Acquire) {
        return;
    }
    let Some(offer) = lock_unpoisoned(&state.delayed_offer).clone() else {
        return;
    };
    if offer.is_passive_remote
        && !evaluate_engine_remote_policy(state, &offer.record).should_apply()
    {
        return;
    }

    let mut render = lock_unpoisoned(&offer.render);
    match &*render {
        DelayedFileRender::Ready(paths) => {
            if let Err(error) = set_hdrop_paths(paths) {
                warn!(%error, "failed publishing staged clipboard files");
                return;
            }
            drop(render);
            *lock_unpoisoned(&state.delayed_offer) = None;
            lock_unpoisoned(&state.revision_tracker)
                .mark_self_write(unsafe { GetClipboardSequenceNumber() });
            state.engine.note_clipboard_materialized(&offer.record, false);
        }
        DelayedFileRender::Pending if start_download => {
            let engine = state.engine.clone();
            let weak_state = Arc::downgrade(state);
            let weak_offer = Arc::downgrade(&offer);
            let record = offer.record.clone();
            let staging_dir = offer.staging_dir.clone();
            let task = state.runtime.spawn(async move {
                let result = engine.stage_file_bundle(&record, &staging_dir).await;
                let (Some(offer), Some(state)) = (weak_offer.upgrade(), weak_state.upgrade()) else {
                    return;
                };
                let mut render = lock_unpoisoned(&offer.render);
                match result {
                    Ok(paths) if !paths.is_empty() => {
                        *render = DelayedFileRender::Ready(paths);
                        let hwnd = state.hwnd.load(Ordering::Acquire);
                        if hwnd != 0 && !state.stop_flag.load(Ordering::Acquire) {
                            unsafe { PostMessageW(hwnd as HWND, WM_UNISYNC_FILE_READY, 0, 0) };
                        }
                    }
                    result => {
                        *render = DelayedFileRender::Pending;
                        if let Err(error) = result {
                            warn!(%error, "failed staging clipboard files");
                        }
                    }
                }
            });
            *render = DelayedFileRender::Downloading(task.abort_handle());
        }
        DelayedFileRender::Pending | DelayedFileRender::Downloading(_) => {}
    }
}

fn set_global_bytes(fmt: u32, data: &[u8]) -> Result<(), PlatformError> {
    unsafe {
        let hmem = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, data.len().max(1));
        if hmem.is_null() {
            return Err(PlatformError::Win32 {
                api: "GlobalAlloc",
                code: GetLastError(),
            });
        }
        let dst = GlobalLock(hmem);
        if dst.is_null() {
            let err = GetLastError();
            GlobalFree(hmem);
            return Err(PlatformError::Win32 {
                api: "GlobalLock",
                code: err,
            });
        }
        ptr::copy_nonoverlapping(data.as_ptr(), dst as *mut u8, data.len());
        GlobalUnlock(hmem);
        if SetClipboardData(fmt, hmem).is_null() {
            let err = GetLastError();
            GlobalFree(hmem);
            return Err(PlatformError::Win32 {
                api: "SetClipboardData",
                code: err,
            });
        }
    }
    Ok(())
}

fn set_hdrop_paths(paths: &[PathBuf]) -> Result<(), PlatformError> {
    let mut wide_list: Vec<u16> = Vec::new();
    let mut non_empty_count = 0usize;
    for p in paths {
        if p.as_os_str().is_empty() {
            continue;
        }
        wide_list.extend(p.as_os_str().encode_wide());
        wide_list.push(0);
        non_empty_count += 1;
    }
    if non_empty_count == 0 {
        return Err(PlatformError::Other(
            "CF_HDROP path list must not be empty".into(),
        ));
    }
    wide_list.push(0); // Double-NUL terminator

    let header_len = size_of::<DROPFILES>();
    let total_bytes = header_len + wide_list.len() * 2;

    let drop_header = DROPFILES {
        pFiles: header_len as u32,
        pt: POINT { x: 0, y: 0 },
        fNC: 0,
        fWide: 1,
    };

    let mut raw = vec![0u8; total_bytes];
    unsafe {
        ptr::copy_nonoverlapping(
            &drop_header as *const DROPFILES as *const u8,
            raw.as_mut_ptr(),
            header_len,
        );
    }
    let path_bytes: Vec<u8> = wide_list.iter().flat_map(|u| u.to_le_bytes()).collect();
    raw[header_len..].copy_from_slice(&path_bytes);

    set_global_bytes(CF_HDROP as u32, &raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::parse_dib_to_bmp;
    use image::{DynamicImage, ImageBuffer, ImageFormat, Rgb};
    use std::io::Cursor;

    #[test]
    fn windows_cloud_clipboard_denial_keeps_copies_local() {
        let policy = PrivacyPolicyConfig::default_enabled();
        for (value, local_only) in [(Some(0), true), (None, true), (Some(1), false)] {
            let mut probe = ClipboardProbe {
                platform: Some(PlatformKind::Windows),
                ..Default::default()
            };
            record_cloud_clipboard_policy(&mut probe.advertised_formats, value);
            assert_eq!(
                matches!(evaluate_capture_policy(&probe, &policy), CaptureDecision::CaptureLocalOnly),
                local_only,
            );
        }
    }
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};
    use tempfile::tempdir;
    use unisync_core::EngineConfig;
    use unisync_protocol::{BlobRef, DeviceId, HlcTimestamp, PasteRepresentation};

    fn make_test_state(engine: Arc<UniSyncEngine>, staging_root: PathBuf) -> SharedHookState {
        SharedHookState {
            automatic_sync: AutomaticClipboardSync::new(engine.clone(), true),
            hwnd: AtomicIsize::new(0),
            engine,
            runtime: Handle::current(),
            write_queue: Mutex::new(VecDeque::new()),
            explicit_generation: AtomicU64::new(0),
            delayed_offer: Mutex::new(None),
            revision_tracker: Mutex::new(WindowsRevisionTracker::new(
                1,
                DEFAULT_MAX_SAME_REV_RETRIES,
            )),
            remote_revision: Mutex::new(WindowsRemoteRevisionState::new()),
            observed_owner_app: Mutex::new(None),
            capture_wake: Arc::new(Notify::new()),
            stop_notify: Arc::new(Notify::new()),
            stop_flag: AtomicBool::new(false),
            listener_registered: AtomicBool::new(false),
            wts_registered: AtomicBool::new(false),
            watchdog_missed_updates: AtomicU32::new(0),
            staging_root,
        }
    }

    async fn start_isolated_engine(dir: &Path) -> Arc<UniSyncEngine> {
        let mut cfg = EngineConfig::default_for(
            dir.to_path_buf(),
            "WinClipboardUnitTest".to_string(),
            PlatformKind::Windows,
        );
        cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;
        UniSyncEngine::start(cfg).await.expect("start engine")
    }

    #[tokio::test]
    async fn automatic_sync_discards_events_from_retired_sessions() {
        let dir = tempdir().unwrap();
        let engine = start_isolated_engine(dir.path()).await;
        let sync = AutomaticClipboardSync::new(engine.clone(), true);
        let mut events = sync.events();
        let previous = sync.session().unwrap();
        engine
            .capture_local_text(
                "Queued clipboard record".into(),
                None,
                None,
                &ClipboardProbe::default(),
            )
            .await
            .unwrap();

        sync.set_enabled(false, || {});
        engine
            .capture_local_text(
                "Clipboard record while disabled".into(),
                None,
                None,
                &ClipboardProbe::default(),
            )
            .await
            .unwrap();
        sync.set_enabled(true, || {});
        let newest = engine
            .capture_local_text(
                "Clipboard record after re-enabling".into(),
                None,
                None,
                &ClipboardProbe::default(),
            )
            .await
            .unwrap()
            .unwrap();

        assert_eq!(previous.commit(|| "stale write"), None);
        let (record, session) = tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                let (event, session) = events.recv().await.unwrap();
                if let EngineEvent::LocalPasteCaptured(record) = event {
                    return (record, session);
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(record.id, newest.id);
        assert!(session.is_active());
        engine.shutdown();
    }

    fn encode_rgb(fmt: ImageFormat) -> Vec<u8> {
        let img: ImageBuffer<Rgb<u8>, Vec<u8>> =
            ImageBuffer::from_fn(4, 3, |x, y| Rgb([(x * 55) as u8, (y * 75) as u8, 90]));
        let mut out = Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(img)
            .write_to(&mut out, fmt)
            .expect("encode");
        out.into_inner()
    }

    #[test]
    fn win32_formats_register_cleanly() {
        let f = formats();
        assert_ne!(f.origin, 0);
        assert_ne!(f.html, 0);
        assert_ne!(f.rtf, 0);
        assert_ne!(f.png, 0);
        assert_ne!(f.jfif, 0);
        assert_ne!(f.jpeg, 0);
        assert_ne!(f.image_jpeg, 0);
        assert_ne!(f.tiff_named, 0);
        assert_ne!(f.image_tiff, 0);
        assert_ne!(f.exclude_monitor, 0);
        assert_ne!(f.can_include_history, 0);
        assert_ne!(f.can_upload_cloud, 0);
        assert_eq!(EPHEMERAL_OTP_PRIVACY_FORMATS.len(), 4);
    }

    #[test]
    fn ephemeral_otp_utf16_encoding_and_match_helper_behave_safely() {
        let encoded = encode_utf16_nul("482910");
        assert_eq!(decode_unicode_text_bytes(&encoded).as_deref(), Some("482910"));

        assert!(clipboard_text_matches_otp(Some("482910"), "482910"));
        assert!(clipboard_text_matches_otp(Some("  482910\r\n"), " 482910 "));
        assert!(!clipboard_text_matches_otp(Some("999999"), "482910"));
        assert!(!clipboard_text_matches_otp(Some("482910 extra"), "482910"));
        assert!(!clipboard_text_matches_otp(None, "482910"));
        assert!(!clipboard_text_matches_otp(Some(""), ""));
        assert!(!clipboard_text_matches_otp(Some("   "), "   "));
    }

    #[tokio::test]
    async fn write_otp_to_clipboard_sets_privacy_markers_and_verified_clear_respects_user_copies() {
        let _lock = win32_clipboard_test_mutex().lock().await;
        let Ok(_backup) = Win32ClipboardBackupGuard::capture() else {
            return;
        };

        assert!(write_otp_to_clipboard("   ").is_err());

        write_otp_to_clipboard("482910").expect("write ephemeral OTP to clipboard");
        {
            open_clipboard_with_retry(ptr::null_mut()).expect("open clipboard");
            let _guard = ClipboardCloseGuard;
            let fmts = formats();
            assert_eq!(read_unicode_text().as_deref(), Some("482910"));
            assert_ne!(unsafe { IsClipboardFormatAvailable(fmts.origin) }, 0);
            assert_ne!(unsafe { IsClipboardFormatAvailable(fmts.exclude_monitor) }, 0);
            assert_eq!(read_dword_format(fmts.can_include_history), Some(0));
            assert_eq!(read_dword_format(fmts.can_upload_cloud), Some(0));
        }

        // Clearing with a non-matching code MUST NOT clear the clipboard.
        assert!(!clear_clipboard_if_matches("999999").expect("non-matching clear"));
        assert_eq!(read_plain_text_now().unwrap().as_deref(), Some("482910"));

        // Clearing with the matching code (trimmed) empties the clipboard cleanly.
        assert!(clear_clipboard_if_matches(" 482910 ").expect("matching clear"));
        assert_eq!(read_plain_text_now().unwrap(), None);

        write_otp_item_to_clipboard(1, "482910").unwrap();
        write_otp_item_to_clipboard(2, "482910").unwrap();
        assert!(!clear_otp_item_if_matches(1, "482910").unwrap());
        assert!(clear_otp_item_if_matches(2, "482910").unwrap());
        write_otp_to_clipboard("482910").unwrap();
        write_plain_text_without_origin("482910").expect("identical foreign copy");
        {
            open_clipboard_with_retry(ptr::null_mut()).unwrap();
            let _guard = ClipboardCloseGuard;
            set_global_bytes(formats().html, b"<strong>482910</strong>\0").unwrap();
        }
        assert!(!clear_clipboard_if_matches("482910").unwrap());
        assert_eq!(read_plain_text_now().unwrap().as_deref(), Some("482910"));
        {
            open_clipboard_with_retry(ptr::null_mut()).unwrap();
            let _guard = ClipboardCloseGuard;
            assert!(matches!(
                read_raw_format_outcome(formats().html),
                RawReadOutcome::Bytes(_)
            ));
        }

        // If the user later copies something else, clearing the old OTP MUST NOT clobber it.
        write_plain_text_without_origin("Quarterly revenue report").expect("write user text");
        assert!(!clear_clipboard_if_matches("482910").expect("must not clobber user copy"));
        assert_eq!(
            read_plain_text_now().unwrap().as_deref(),
            Some("Quarterly revenue report")
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn prepare_clipboard_write_rejects_fetch_and_decode_failures_before_touching_clipboard() {
        let dir = tempdir().unwrap();
        let engine = start_isolated_engine(dir.path()).await;
        let state = make_test_state(engine.clone(), dir.path().join("staging"));

        let dev = DeviceId::from_ed25519_pub(&[7u8; 32]);
        let hlc = HlcTimestamp::new(2000, 0, dev);

        // 1. Missing remote blob (fetch failure) -> Err before OpenClipboard / EmptyClipboard
        let missing_blob_rec = PasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: dev,
            created_hlc: hlc,
            updated_hlc: hlc,
            primary_type: PasteType::Image,
            content_hash: [0xAB; 32],
            representations: vec![PasteRepresentation {
                rep_type: PasteType::Image,
                mime_type: "image/tiff".into(),
                inline_data: None,
                blob_ref: Some(BlobRef {
                    blob_hash: [0xAB; 32],
                    total_size_bytes: 512,
                    file_name: Some("missing.tiff".into()),
                    image_width: Some(4),
                    image_height: Some(3),
                    thumbnail_bytes: None,
                    file_manifest: Vec::new(),
                }),
                size_bytes: 512,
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
            total_size_bytes: 512,
            expires_at_ms: None,
            relay_seen: Vec::new(),
            otp_info: None,
        };
        let fetch_res =
            prepare_clipboard_write_async(&state, &missing_blob_rec, false, true, false).await;
        assert!(
            fetch_res.is_err(),
            "missing remote blob must fail before EmptyClipboard"
        );

        // 2. Corrupt inline image bytes (decode failure) -> Err before OpenClipboard / EmptyClipboard
        let corrupt_rec = PasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: dev,
            created_hlc: hlc,
            updated_hlc: hlc,
            primary_type: PasteType::Image,
            content_hash: [0xCD; 32],
            representations: vec![PasteRepresentation {
                rep_type: PasteType::Image,
                mime_type: "image/png".into(),
                inline_data: Some(b"\x89PNG\r\n\x1a\ncorrupt-payload".to_vec()),
                blob_ref: None,
                size_bytes: 23,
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
            total_size_bytes: 23,
            expires_at_ms: None,
            relay_seen: Vec::new(),
            otp_info: None,
        };
        let decode_res =
            prepare_clipboard_write_async(&state, &corrupt_rec, false, true, false).await;
        assert!(
            decode_res.is_err(),
            "corrupt image must fail decode before EmptyClipboard"
        );

        // 3. Valid cached TIFF blob from macOS -> MIME-correct TIFF + PNG + CF_DIB prepared cleanly
        let tiff_bytes = encode_rgb(ImageFormat::Tiff);
        let tiff_hash = engine.blob_store().put_bytes(&tiff_bytes).unwrap();
        let valid_tiff_rec = PasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: dev,
            created_hlc: hlc,
            updated_hlc: hlc,
            primary_type: PasteType::Image,
            content_hash: tiff_hash,
            representations: vec![PasteRepresentation {
                rep_type: PasteType::Image,
                mime_type: "image/tiff".into(),
                inline_data: None,
                blob_ref: Some(BlobRef {
                    blob_hash: tiff_hash,
                    total_size_bytes: tiff_bytes.len() as u64,
                    file_name: Some("screenshot.tiff".into()),
                    image_width: Some(4),
                    image_height: Some(3),
                    thumbnail_bytes: None,
                    file_manifest: Vec::new(),
                }),
                size_bytes: tiff_bytes.len() as u64,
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
            total_size_bytes: tiff_bytes.len() as u64,
            expires_at_ms: None,
            relay_seen: Vec::new(),
            otp_info: None,
        };
        let prepared =
            prepare_clipboard_write_async(&state, &valid_tiff_rec, false, true, false)
                .await
                .expect("valid TIFF blob should prepare cleanly");
        match prepared {
            PreparedClipboardWrite::Image(img) => {
                assert_eq!(img.tiff_bytes.as_deref(), Some(tiff_bytes.as_slice()));
                assert!(img.png_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
                assert!(parse_dib_to_bmp(&img.dib_bytes).is_some());
            }
            _ => panic!("expected PreparedClipboardWrite::Image"),
        }

        engine.shutdown();
    }

    #[test]
    fn normalize_hdrop_paths_deduplicates_case_insensitively_and_filters_missing() {
        let dir = tempdir().unwrap();
        let readme = dir.path().join("README.md");
        std::fs::write(&readme, b"# synthetic").unwrap();
        let readme_lower = PathBuf::from(readme.to_string_lossy().to_lowercase());
        let missing = dir.path().join("MISSING.md");

        let normalized = normalize_hdrop_paths(vec![readme.clone(), missing, readme_lower]);
        assert_eq!(normalized.len(), 1);
        assert_eq!(normalized[0], readme);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn prepare_clipboard_write_async_distinguishes_passive_delayed_and_eager_file_writes() {
        let dir = tempdir().unwrap();
        let engine = start_isolated_engine(dir.path()).await;
        let state = make_test_state(engine.clone(), dir.path().join("staging"));
        let dev = DeviceId::from_ed25519_pub(&[9u8; 32]);
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        let hlc = HlcTimestamp::new(now_ms, 0, dev);

        let missing_file_rec = PasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: dev,
            created_hlc: hlc,
            updated_hlc: hlc,
            primary_type: PasteType::File,
            content_hash: [0x55; 32],
            representations: vec![PasteRepresentation {
                rep_type: PasteType::File,
                mime_type: "application/octet-stream".into(),
                inline_data: None,
                blob_ref: Some(BlobRef {
                    blob_hash: [0x55; 32],
                    total_size_bytes: 24,
                    file_name: Some("README.md".into()),
                    image_width: None,
                    image_height: None,
                    thumbnail_bytes: None,
                    file_manifest: vec![unisync_protocol::FileEntry {
                        relative_path: "README.md".into(),
                        size_bytes: 24,
                        blake3: [0x55; 32],
                        is_dir: false,
                        unix_mode: None,
                    }],
                }),
                size_bytes: 24,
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
            total_size_bytes: 24,
            expires_at_ms: None,
            relay_seen: Vec::new(),
            otp_info: None,
        };

        assert!(unisync_desktop_clipboard::file_clipboard_text_fallback(&missing_file_rec).is_none());
        let mut file_with_text = missing_file_rec.clone();
        let text = b"Companion text";
        file_with_text.representations.push(PasteRepresentation {
            rep_type: PasteType::Text,
            mime_type: "text/plain".into(),
            inline_data: Some(text.to_vec()),
            blob_ref: None,
            size_bytes: text.len() as u64,
        });
        let fallback =
            unisync_desktop_clipboard::file_clipboard_text_fallback(&file_with_text).unwrap();
        assert_eq!(fallback.primary_type, PasteType::Text);
        assert_eq!(fallback.representations.len(), 1);
        assert_eq!(fallback.plain_text_preview().as_deref(), Some("Companion text"));

        // The optional delayed mode can still create an offer without staging bytes.
        let passive =
            prepare_clipboard_write_async(&state, &missing_file_rec, false, false, true)
                .await
                .expect("delayed file mode should prepare an offer");
        assert!(matches!(passive, PreparedClipboardWrite::DelayedFile(_)));

        assert!(
            prepare_clipboard_write_async(&state, &missing_file_rec, false, true, true)
                .await
                .is_err(),
            "automatic clipboard sync must not publish an unstaged file"
        );

        // Explicit eager write (desktop Copy / Auto-paste) MUST fail if the file cannot be staged
        let eager_missing =
            prepare_clipboard_write_async(&state, &missing_file_rec, false, true, false).await;
        assert!(
            eager_missing.is_err(),
            "explicit file write must report failure when remote blob is unavailable"
        );

        // When blob is available locally, eager file write stages verified paths cleanly
        let payload = b"# Synthetic README cached\n";
        let hash = engine.blob_store().put_bytes(payload).unwrap();
        let mut cached_rec = missing_file_rec;
        cached_rec.content_hash = hash;
        cached_rec.total_size_bytes = payload.len() as u64;
        let file_rep = &mut cached_rec.representations[0];
        file_rep.size_bytes = payload.len() as u64;
        if let Some(bref) = file_rep.blob_ref.as_mut() {
            bref.blob_hash = hash;
            bref.total_size_bytes = payload.len() as u64;
            bref.file_manifest[0].blake3 = hash;
            bref.file_manifest[0].size_bytes = payload.len() as u64;
        }
        engine
            .storage()
            .insert_or_merge_paste(&cached_rec, &[], false)
            .expect("persist cached file record in storage");
        let eager_ok =
            prepare_clipboard_write_async(&state, &cached_rec, false, true, true)
                .await
                .expect("automatic sync should prepare ready file paths");
        match eager_ok {
            PreparedClipboardWrite::AutomaticFiles(files) => {
                assert_eq!(files.paths().len(), 1);
                assert_eq!(std::fs::read(&files.paths()[0]).unwrap(), payload);
            }
            _ => panic!("expected a staged automatic file offer"),
        }

        engine.shutdown();
    }

    fn win32_clipboard_test_mutex() -> &'static tokio::sync::Mutex<()> {
        static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
    }

    struct Win32ClipboardBackupGuard {
        saved: Vec<(u32, Vec<u8>)>,
    }

    impl Win32ClipboardBackupGuard {
        fn capture() -> Result<Self, PlatformError> {
            open_clipboard_with_retry_budget(ptr::null_mut(), Duration::from_millis(500))?;
            let _guard = ClipboardCloseGuard;
            let mut saved = Vec::new();
            let mut fmt = 0u32;
            loop {
                fmt = unsafe { EnumClipboardFormats(fmt) };
                if fmt == 0 {
                    break;
                }
                // Skip non-HGLOBAL GDI/display/private handles that cannot be GlobalLock'd safely.
                if matches!(
                    fmt,
                    2 | 3 | 4 | 5 | 9 | 10 | 11 | 12 | 14 | 0x80 | 0x81 | 0x82 | 0x83 | 0x8E
                ) || (0x0200..=0x03FF).contains(&fmt)
                {
                    continue;
                }
                if let Some(bytes) = read_raw_format(fmt) {
                    if bytes.len() <= 16 * 1024 * 1024 {
                        saved.push((fmt, bytes));
                    }
                }
            }
            Ok(Self { saved })
        }
    }

    impl Drop for Win32ClipboardBackupGuard {
        fn drop(&mut self) {
            if open_clipboard_with_retry_budget(ptr::null_mut(), Duration::from_millis(500)).is_ok()
            {
                let _guard = ClipboardCloseGuard;
                unsafe {
                    EmptyClipboard();
                }
                for (fmt, data) in &self.saved {
                    let _ = set_global_bytes(*fmt, data);
                }
            }
        }
    }

    fn write_explorer_style_hdrop_with_companion_text(
        paths: &[PathBuf],
        companion_text: Option<&str>,
    ) -> Result<(), PlatformError> {
        open_clipboard_with_retry_budget(ptr::null_mut(), Duration::from_millis(500))?;
        let _guard = ClipboardCloseGuard;
        unsafe {
            EmptyClipboard();
        }
        set_hdrop_paths(paths)?;
        if let Some(txt) = companion_text {
            let wide: Vec<u16> = txt.encode_utf16().chain(std::iter::once(0)).collect();
            let bytes: Vec<u8> = wide.iter().flat_map(|u| u.to_le_bytes()).collect();
            set_global_bytes(CF_UNICODETEXT as u32, &bytes)?;
        }
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn native_windows_clipboard_captures_explorer_readme_burst_and_verifies_first_paste()
    {
        let _lock = win32_clipboard_test_mutex().lock().await;
        let Ok(_backup) = Win32ClipboardBackupGuard::capture() else {
            eprintln!("skipping native Win32 clipboard test: desktop clipboard unavailable");
            return;
        };

        let sender_dir = tempdir().unwrap();
        let receiver_dir = tempdir().unwrap();
        let sender = start_isolated_engine(sender_dir.path()).await;
        let receiver = start_isolated_engine(receiver_dir.path()).await;
        let mut rx_events = receiver.subscribe();
        let mut tx_events = sender.subscribe();

        let pin = sender
            .start_pairing_acceptor(unisync_protocol::PairingMode::Pin6, 120)
            .unwrap()
            .pin6
            .unwrap();
        receiver
            .pair_with_pin(sender.local_quic_addr(), &pin)
            .await
            .expect("pair isolated sender and receiver");
        tokio::time::sleep(Duration::from_millis(80)).await;

        let sender_svc =
            WindowsClipboardService::start(sender.clone(), sender_dir.path().join("staging"))
                .expect("start sender WindowsClipboardService");

        let readme = sender_dir.path().join("README.md");
        let readme_bytes = b"# Synthetic Windows Explorer README\nverified end-to-end\n";
        std::fs::write(&readme, readme_bytes).unwrap();
        let readme_upper = PathBuf::from(readme.to_string_lossy().to_uppercase());

        // 1. Simulate Windows Explorer copy of README.md with duplicate-cased CF_HDROP + companion text,
        //    followed 120ms later by a second Explorer flush notification with the same README.md.
        write_explorer_style_hdrop_with_companion_text(
            &[readme.clone(), readme_upper],
            Some("README.md"),
        )
        .expect("write initial Explorer-style CF_HDROP");

        let first_remote = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                match rx_events.recv().await {
                    Ok(EngineEvent::RemotePasteReceived(rec)) => return rec,
                    _ => continue,
                }
            }
        })
        .await
        .expect("receiver should receive README.md over QUIC");
        assert_eq!(first_remote.primary_type, PasteType::File);
        assert_eq!(
            first_remote.plain_text_preview().as_deref(),
            Some("README.md")
        );

        // Emit a second Win32 clipboard burst with the exact same README.md
        tokio::time::sleep(Duration::from_millis(120)).await;
        write_explorer_style_hdrop_with_companion_text(
            std::slice::from_ref(&readme),
            Some("README.md"),
        )
            .expect("write follow-up Explorer burst");

        let duplicate_remote = tokio::time::timeout(Duration::from_millis(450), async {
            loop {
                match rx_events.recv().await {
                    Ok(EngineEvent::RemotePasteReceived(rec)) => return rec,
                    _ => continue,
                }
            }
        })
        .await;
        assert!(
            duplicate_remote.is_err(),
            "Explorer follow-up burst must NOT produce a duplicate live file arrival"
        );
        assert_eq!(sender.storage().all_visible_items().unwrap().len(), 1);
        assert_eq!(receiver.storage().all_visible_items().unwrap().len(), 1);

        sender_svc.stop();

        // 2. Verify the first paste sees the staged file after passive clipboard publication.
        let receiver_svc =
            WindowsClipboardService::start(receiver.clone(), receiver_dir.path().join("staging"))
                .expect("start receiver WindowsClipboardService");


        receiver_svc.write_record(first_remote.clone(), false);
        // Wait for the ready path list to be published with the origin marker.
        tokio::time::timeout(Duration::from_secs(3), async {
            let fmts = formats();
            loop {
                if unsafe {
                    IsClipboardFormatAvailable(fmts.origin) != 0
                        && IsClipboardFormatAvailable(CF_HDROP as u32) != 0
                } {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("passive remote write should advertise staged CF_HDROP");

        let rendered_paths = tokio::task::spawn_blocking(|| -> Result<Vec<PathBuf>, PlatformError> {
            open_clipboard_with_retry_budget(ptr::null_mut(), Duration::from_millis(200))?;
            let _guard = ClipboardCloseGuard;
            Ok(read_hdrop_files())
        })
        .await
        .unwrap()
        .expect("file paths must be readable on the first request");
        assert_eq!(rendered_paths.len(), 1);
        assert_eq!(std::fs::read(&rendered_paths[0]).unwrap(), readme_bytes);

        // Wait past coalesce window and verify receiver did NOT recapture its own materialized file
        let echo = tokio::time::timeout(Duration::from_millis(400), async {
            loop {
                match tx_events.recv().await {
                    Ok(EngineEvent::RemotePasteReceived(rec)) => return rec,
                    _ => continue,
                }
            }
        })
        .await;
        assert!(
            echo.is_err(),
            "materialized CF_HDROP must never echo back to sender"
        );
        assert_eq!(receiver.storage().all_visible_items().unwrap().len(), 1);

        // 3. Test awaitable explicit write_record_and_wait (desktop paste_item / Auto-paste path):
        //    (a) Offline/missing remote file MUST return Err without wiping previous clipboard
        let mut missing_rec = first_remote.clone();
        missing_rec.id = Uuid::now_v7();
        missing_rec.content_hash = [0xEE; 32];
        if let Some(bref) = missing_rec.representations[0].blob_ref.as_mut() {
            bref.blob_hash = [0xEE; 32];
            bref.file_manifest[0].blake3 = [0xEE; 32];
        }
        let offline_err = receiver_svc
            .write_record_and_wait(missing_rec, false)
            .await;
        assert!(
            offline_err.is_err(),
            "explicit file Copy/Auto-paste must propagate failure when fetch fails"
        );

        //    (b) Valid file write_record_and_wait resolves ONLY AFTER staged CF_HDROP + UniSyncOrigin
        //        are written and CloseClipboard() has completed (zero race for Auto-paste!).
        receiver_svc
            .write_record_and_wait(first_remote.clone(), false)
            .await
            .expect("explicit eager file write_record_and_wait should succeed");
        let immediate_paths =
            tokio::task::spawn_blocking(|| -> Result<(bool, Vec<PathBuf>), PlatformError> {
                open_clipboard_with_retry_budget(ptr::null_mut(), Duration::from_millis(200))?;
                let _guard = ClipboardCloseGuard;
                let has_origin = unsafe { IsClipboardFormatAvailable(formats().origin) != 0 };
                Ok((has_origin, read_hdrop_files()))
            })
            .await
            .unwrap()
            .expect("clipboard must be closed and readable immediately after write_record_and_wait");
        assert!(immediate_paths.0, "explicit write must carry UniSyncOrigin");
        assert_eq!(immediate_paths.1.len(), 1);
        assert_eq!(std::fs::read(&immediate_paths.1[0]).unwrap(), readme_bytes);

        //    (c) Explicit plain-text write_record_and_wait resolves immediately with readable text
        let text_payload = "UniSync awaitable explicit paste check";
        let dev = receiver.device_id();
        let hlc = HlcTimestamp::new(9000, 0, dev);
        let text_rec = PasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: dev,
            created_hlc: hlc,
            updated_hlc: hlc,
            primary_type: PasteType::Text,
            content_hash: [0x42; 32],
            representations: vec![PasteRepresentation {
                rep_type: PasteType::Text,
                mime_type: "text/plain; charset=utf-8".into(),
                inline_data: Some(text_payload.as_bytes().to_vec()),
                blob_ref: None,
                size_bytes: text_payload.len() as u64,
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
            total_size_bytes: text_payload.len() as u64,
            expires_at_ms: None,
            relay_seen: Vec::new(),
            otp_info: None,
        };
        receiver_svc
            .write_record_and_wait(text_rec, true)
            .await
            .expect("explicit text write_record_and_wait should succeed");
        let immediate_text =
            tokio::task::spawn_blocking(|| -> Result<Option<String>, PlatformError> {
                open_clipboard_with_retry_budget(ptr::null_mut(), Duration::from_millis(200))?;
                let _guard = ClipboardCloseGuard;
                Ok(read_unicode_text())
            })
            .await
            .unwrap()
            .expect("read back text immediately");
        assert_eq!(immediate_text.as_deref(), Some(text_payload));

        receiver_svc.stop();
        sender.shutdown();
        receiver.shutdown();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn native_windows_delayed_hdrop_owner_render_captures_readme_once() {
        let _lock = win32_clipboard_test_mutex().lock().await;
        let Ok(_backup) = Win32ClipboardBackupGuard::capture() else {
            eprintln!("skipping native Win32 delayed owner test: desktop clipboard unavailable");
            return;
        };

        let dir = tempdir().unwrap();
        let engine = start_isolated_engine(dir.path()).await;
        let mut events = engine.subscribe();
        let svc = WindowsClipboardService::start(engine.clone(), dir.path().join("staging"))
            .expect("start WindowsClipboardService");

        let readme = dir.path().join("README.md");
        std::fs::write(&readme, b"# Delayed Explorer-like CF_HDROP\n").unwrap();

        // Spawn a helper Win32 owner window that advertises DELAYED CF_HDROP (NULL handle) +
        // companion CF_UNICODETEXT("README.md"), mimicking Explorer's OleSetClipboard delayed render!
        static DELAYED_OWNER_STATE: Mutex<Option<(PathBuf, isize)>> = Mutex::new(None);
        unsafe extern "system" fn delayed_owner_wndproc(
            hwnd: HWND,
            msg: u32,
            wparam: WPARAM,
            lparam: LPARAM,
        ) -> LRESULT {
            if msg == WM_RENDERFORMAT && wparam as u32 == CF_HDROP as u32 {
                if let Some((path, _)) = DELAYED_OWNER_STATE.lock().unwrap().as_ref() {
                    let _ = set_hdrop_paths(std::slice::from_ref(path));
                }
                return 0;
            }
            if msg == WM_UNISYNC_STOP {
                PostQuitMessage(0);
                return 0;
            }
            let orig = DELAYED_OWNER_STATE
                .lock()
                .unwrap()
                .as_ref()
                .map(|(_, o)| *o)
                .unwrap_or(0);
            if orig != 0 {
                let proc_fn: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT =
                    std::mem::transmute(orig);
                proc_fn(hwnd, msg, wparam, lparam)
            } else {
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
        }

        let (owner_tx, owner_rx) = std::sync::mpsc::channel::<isize>();
        let owner_readme = readme.clone();
        let owner_thread = std::thread::spawn(move || {
            let class_name: Vec<u16> = "STATIC".encode_utf16().chain(std::iter::once(0)).collect();
            let title: Vec<u16> = "UniSyncDelayedOwnerTest"
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let hinstance = unsafe { GetModuleHandleW(ptr::null()) };
            let hwnd = unsafe {
                CreateWindowExW(
                    0,
                    class_name.as_ptr(),
                    title.as_ptr(),
                    0,
                    0,
                    0,
                    0,
                    0,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    hinstance,
                    ptr::null(),
                )
            };
            let orig = unsafe {
                SetWindowLongPtrW(
                    hwnd,
                    GWLP_WNDPROC,
                    delayed_owner_wndproc as *const () as isize,
                )
            };
            *DELAYED_OWNER_STATE.lock().unwrap() = Some((owner_readme, orig));
            if open_clipboard_with_retry_budget(hwnd, Duration::from_millis(500)).is_ok() {
                unsafe {
                    EmptyClipboard();
                    SetClipboardData(CF_HDROP as u32, ptr::null_mut());
                    let wide: Vec<u16> =
                        "README.md".encode_utf16().chain(std::iter::once(0)).collect();
                    let bytes: Vec<u8> = wide.iter().flat_map(|u| u.to_le_bytes()).collect();
                    let _ = set_global_bytes(CF_UNICODETEXT as u32, &bytes);
                    CloseClipboard();
                }
            }
            let _ = owner_tx.send(hwnd as isize);
            let mut msg: MSG = unsafe { std::mem::zeroed() };
            while unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) } > 0 {
                unsafe {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            unsafe {
                DestroyWindow(hwnd);
            }
            *DELAYED_OWNER_STATE.lock().unwrap() = None;
        });

        let owner_hwnd = owner_rx.recv().expect("delayed owner hwnd");

        let captured = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                match events.recv().await {
                    Ok(EngineEvent::LocalPasteCaptured(rec)) => return rec,
                    _ => continue,
                }
            }
        })
        .await
        .expect("WindowsClipboardService should capture delayed CF_HDROP README.md");
        assert_eq!(captured.primary_type, PasteType::File);
        assert_eq!(captured.plain_text_preview().as_deref(), Some("README.md"));

        // Ensure no second duplicate capture fires after WM_RENDERFORMAT completes
        let dup = tokio::time::timeout(Duration::from_millis(450), async {
            loop {
                match events.recv().await {
                    Ok(EngineEvent::LocalPasteCaptured(rec)) => return rec,
                    _ => continue,
                }
            }
        })
        .await;
        assert!(
            dup.is_err(),
            "delayed CF_HDROP owner render must NOT trigger duplicate capture"
        );
        assert_eq!(engine.storage().all_visible_items().unwrap().len(), 1);

        unsafe {
            PostMessageW(owner_hwnd as HWND, WM_UNISYNC_STOP, 0, 0);
        }
        let _ = owner_thread.join();
        svc.stop();
        engine.shutdown();
    }

    fn write_plain_text_without_origin(text: &str) -> Result<u32, PlatformError> {
        open_clipboard_with_retry_budget(ptr::null_mut(), Duration::from_millis(500))?;
        let _guard = ClipboardCloseGuard;
        unsafe {
            EmptyClipboard();
        }
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes: Vec<u8> = wide.iter().flat_map(|u| u.to_le_bytes()).collect();
        set_global_bytes(CF_UNICODETEXT as u32, &bytes)?;
        Ok(unsafe { GetClipboardSequenceNumber() })
    }

    fn read_plain_text_now() -> Result<Option<String>, PlatformError> {
        open_clipboard_with_retry_budget(ptr::null_mut(), Duration::from_millis(500))?;
        let _guard = ClipboardCloseGuard;
        Ok(read_unicode_text())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn native_windows_automatic_sync_switch_preserves_manual_actions_and_history() {
        let _lock = win32_clipboard_test_mutex().lock().await;
        let Ok(_backup) = Win32ClipboardBackupGuard::capture() else {
            eprintln!("skipping native Win32 switch test: desktop clipboard unavailable");
            return;
        };

        let dir = tempdir().unwrap();
        let peer_dir = tempdir().unwrap();
        let engine = start_isolated_engine(dir.path()).await;
        let peer = start_isolated_engine(peer_dir.path()).await;
        let pin = peer
            .start_pairing_acceptor(unisync_protocol::PairingMode::Pin6, 120)
            .unwrap()
            .pin6
            .unwrap();
        engine
            .pair_with_pin(peer.local_quic_addr(), &pin)
            .await
            .unwrap();
        let service = WindowsClipboardService::start_with_automatic_sync(
            engine.clone(),
            dir.path().join("staging"),
            false,
        )
        .unwrap();

        let local_text = "PRO-45 local copy while automatic sync is off";
        let local_seq = write_plain_text_without_origin(local_text).unwrap();
        let mut history_events = engine.subscribe();
        let remote_text = "PRO-45 incoming history while automatic sync is off";
        let remote = peer
            .capture_local_text(remote_text.into(), None, None, &ClipboardProbe::default())
            .await
            .unwrap()
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(EngineEvent::RemotePasteReceived(item)) = history_events.recv().await {
                    if item.id == remote.id {
                        break;
                    }
                }
            }
        })
        .await
        .expect("remote arrived in history with automatic sync disabled");
        tokio::time::sleep(DEFAULT_INITIAL_COALESCE * 3).await;
        assert_eq!(read_plain_text_now().unwrap().as_deref(), Some(local_text));
        assert!(!service.is_sequence_handled(local_seq));
        assert_eq!(engine.storage().all_visible_items().unwrap().len(), 1);

        let manual_text = read_plain_text_now().unwrap().unwrap();
        let manual = engine
            .capture_local_text(manual_text, None, None, &ClipboardProbe::default())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(manual.plain_text_preview().as_deref(), Some(local_text));
        service
            .write_record_and_wait(remote.clone(), true)
            .await
            .unwrap();
        assert_eq!(read_plain_text_now().unwrap().as_deref(), Some(remote_text));

        let queued_record = peer
            .capture_local_text(
                "PRO-45 stale prepared clipboard write".into(),
                None,
                None,
                &ClipboardProbe::default(),
            )
            .await
            .unwrap()
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(EngineEvent::RemotePasteReceived(item)) = history_events.recv().await {
                    if item.id == queued_record.id {
                        break;
                    }
                }
            }
        })
        .await
        .expect("second remote item arrived with automatic sync disabled");
        service.set_automatic_sync(true);
        let first_session = service.shared.automatic_sync.session().unwrap();
        service.set_automatic_sync(false);
        service.set_automatic_sync(true);
        // Simulate a prepared write still waiting on the HWND after its session ended.
        let baseline_seq = unsafe { GetClipboardSequenceNumber() };
        let prepared = prepare_text_write(&queued_record, false).unwrap();
        apply_prepared_write_now(
            service.hwnd as HWND,
            &service.shared,
            &queued_record,
            false,
            PreparedClipboardWrite::Text(prepared),
            Some(PassiveRemoteGuard {
                baseline_seq,
                session: first_session,
            }),
            None,
        )
        .unwrap();
        assert_eq!(read_plain_text_now().unwrap().as_deref(), Some(remote_text));

        let enabled_text = "PRO-45 new local copy after re-enabling";
        write_plain_text_without_origin(enabled_text).unwrap();
        let enabled_seq = unsafe { GetClipboardSequenceNumber() };
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(EngineEvent::LocalPasteCaptured(item)) = history_events.recv().await {
                    if item.plain_text_preview().as_deref() == Some(enabled_text) {
                        break;
                    }
                }
            }
        })
        .await
        .expect("native local capture resumed");
        tokio::time::timeout(Duration::from_secs(5), async {
            while service
                .shared
                .revision_tracker
                .lock()
                .expect("revision tracker lock")
                .committed_seq()
                != Some(enabled_seq)
            {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("local clipboard revision committed");

        let enabled_remote_text = "PRO-45 new incoming clipboard after re-enabling";
        peer.capture_local_text(
            enabled_remote_text.into(),
            None,
            None,
            &ClipboardProbe::default(),
        )
        .await
        .unwrap()
        .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if read_plain_text_now().unwrap().as_deref() == Some(enabled_remote_text) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("automatic incoming clipboard write resumed");

        service.stop();
        engine.shutdown();
        peer.shutdown();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn native_windows_remote_paste_respects_policy_modes_size_cap_local_revision_and_manual_copy()
    {
        let _lock = win32_clipboard_test_mutex().lock().await;
        let Ok(_backup) = Win32ClipboardBackupGuard::capture() else {
            eprintln!("skipping native Win32 policy test: desktop clipboard unavailable");
            return;
        };

        let sender_dir = tempdir().unwrap();
        let receiver_dir = tempdir().unwrap();
        let sender = start_isolated_engine(sender_dir.path()).await;
        let receiver = start_isolated_engine(receiver_dir.path()).await;
        let mut rx_events = receiver.subscribe();

        let pin = sender
            .start_pairing_acceptor(unisync_protocol::PairingMode::Pin6, 120)
            .unwrap()
            .pin6
            .unwrap();
        receiver
            .pair_with_pin(sender.local_quic_addr(), &pin)
            .await
            .expect("pair isolated engines");
        tokio::time::sleep(Duration::from_millis(80)).await;

        use unisync_core::{ClipboardDownloadMode, ClipboardDownloadPolicy};
        let off = ClipboardDownloadPolicy {
            mode: ClipboardDownloadMode::Off,
            limit_bytes: 0,
        };
        let text_only = ClipboardDownloadPolicy {
            mode: ClipboardDownloadMode::TextOnly,
            limit_bytes: 0,
        };
        let cap_128 = ClipboardDownloadPolicy {
            mode: ClipboardDownloadMode::SizeLimit,
            limit_bytes: 128,
        };

        let initial_sentinel = "UniSync QA local sentinel — must not be overwritten";
        write_plain_text_without_origin(initial_sentinel).expect("seed local sentinel");

        receiver
            .set_clipboard_download_policy(off, false)
            .expect("set receiver policy Off");
        let receiver_svc =
            WindowsClipboardService::start(receiver.clone(), receiver_dir.path().join("staging"))
                .expect("start receiver service in Off mode");

        // 1. Policy Off: remote text arrives in history ONLY, OS clipboard stays untouched
        let off_text = "QA remote text while Off";
        let sent_off = sender
            .capture_local_text(off_text.into(), None, None, &ClipboardProbe::default())
            .await
            .unwrap()
            .expect("capture off text");
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(EngineEvent::RemotePasteReceived(rec)) = rx_events.recv().await {
                    if rec.id == sent_off.id {
                        return;
                    }
                }
            }
        })
        .await
        .expect("receiver received remote text in Off mode");
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(
            read_plain_text_now().unwrap().as_deref(),
            Some(initial_sentinel),
            "Off mode must NEVER overwrite local OS clipboard"
        );

        // Explicit manual write_record_and_wait MUST still work even while policy is Off!
        receiver_svc
            .write_record_and_wait(sent_off.clone(), true)
            .await
            .expect("manual write must succeed even when auto policy is Off");
        assert_eq!(read_plain_text_now().unwrap().as_deref(), Some(off_text));

        // 2. Policy TextOnly: remote text auto-applies, but remote image & file NEVER pull or apply
        receiver
            .set_clipboard_download_policy(text_only, false)
            .expect("set receiver policy TextOnly");
        let text_only_msg = "QA remote text in TextOnly mode";
        let sent_text_only = sender
            .capture_local_text(text_only_msg.into(), None, None, &ClipboardProbe::default())
            .await
            .unwrap()
            .expect("capture text_only msg");
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if read_plain_text_now().ok().flatten().as_deref() == Some(text_only_msg) {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("TextOnly mode must auto-apply remote text when no newer local copy exists");

        // Remote image under TextOnly -> history only, ZERO blob pull, clipboard remains text_only_msg
        let png_bytes = encode_rgb(ImageFormat::Png);
        let sent_img = sender
            .capture_local_image(
                png_bytes.clone(),
                "image/png".into(),
                Some(4),
                Some(3),
                None,
                &ClipboardProbe::default(),
            )
            .await
            .unwrap()
            .expect("capture remote image");
        let img_hash = sent_img.representations[0].blob_ref.as_ref().unwrap().blob_hash;
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(EngineEvent::RemotePasteReceived(rec)) = rx_events.recv().await {
                    if rec.id == sent_img.id {
                        return;
                    }
                }
            }
        })
        .await
        .expect("receiver received remote image metadata");
        tokio::time::sleep(Duration::from_millis(250)).await;
        assert!(
            !receiver.blob_store().has_blob(&img_hash),
            "TextOnly policy must NEVER auto-pull remote image blob"
        );
        assert_eq!(
            read_plain_text_now().unwrap().as_deref(),
            Some(text_only_msg),
            "TextOnly policy must NEVER clobber clipboard on remote image arrival"
        );

        // Remote file under TextOnly -> history only, ZERO CF_HDROP applied
        let sample_file = sender_dir.path().join("qa-policy-sample.txt");
        std::fs::write(&sample_file, vec![b'A'; 256]).unwrap();
        let sent_file = sender
            .capture_local_files(vec![sample_file.clone()], &ClipboardProbe::default())
            .await
            .unwrap()
            .expect("capture remote file");
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(EngineEvent::RemotePasteReceived(rec)) = rx_events.recv().await {
                    if rec.id == sent_file.id {
                        return;
                    }
                }
            }
        })
        .await
        .expect("receiver received remote file metadata");
        tokio::time::sleep(Duration::from_millis(250)).await;
        assert_eq!(
            unsafe { IsClipboardFormatAvailable(CF_HDROP as u32) },
            0,
            "TextOnly policy must NEVER apply CF_HDROP to Windows clipboard"
        );
        assert_eq!(
            read_plain_text_now().unwrap().as_deref(),
            Some(text_only_msg)
        );

        // 3. Policy SizeLimit(128 bytes): 256-byte file stays blocked; 40-byte file applies CF_HDROP
        receiver
            .set_clipboard_download_policy(cap_128, false)
            .expect("set receiver policy SizeLimit(128)");
        let large_file = sender_dir.path().join("over-cap.txt");
        std::fs::write(&large_file, vec![b'B'; 256]).unwrap();
        let sent_large = sender
            .capture_local_files(vec![large_file], &ClipboardProbe::default())
            .await
            .unwrap()
            .expect("capture over-cap file");
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(EngineEvent::RemotePasteReceived(rec)) = rx_events.recv().await {
                    if rec.id == sent_large.id {
                        return;
                    }
                }
            }
        })
        .await
        .expect("receiver received over-cap file metadata");
        tokio::time::sleep(Duration::from_millis(250)).await;
        assert_eq!(
            unsafe { IsClipboardFormatAvailable(CF_HDROP as u32) },
            0,
            "Over-limit file must NEVER apply CF_HDROP to Windows clipboard"
        );

        let small_file = sender_dir.path().join("under-cap.txt");
        std::fs::write(&small_file, b"small 40-byte file fits inside 128B cap").unwrap();
        let sent_small = sender
            .capture_local_files(vec![small_file], &ClipboardProbe::default())
            .await
            .unwrap()
            .expect("capture under-cap file");
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if unsafe {
                    IsClipboardFormatAvailable(formats().origin) != 0
                        && IsClipboardFormatAvailable(CF_HDROP as u32) != 0
                } {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("Under-limit file should publish staged CF_HDROP to Windows clipboard");
        let staged_paths = tokio::task::spawn_blocking(|| -> Result<Vec<PathBuf>, PlatformError> {
            open_clipboard_with_retry_budget(ptr::null_mut(), Duration::from_millis(200))?;
            let _guard = ClipboardCloseGuard;
            Ok(read_hdrop_files())
        })
        .await
        .unwrap()
        .unwrap();
        assert_eq!(staged_paths.len(), 1);
        assert_eq!(
            std::fs::read(&staged_paths[0]).unwrap(),
            b"small 40-byte file fits inside 128B cap"
        );
        assert_eq!(sent_small.primary_type, PasteType::File);

        // 4. Newer local copy guard: if local clipboard sequence moved before/while passive write
        //    commits, apply_prepared_write_now MUST abort before EmptyClipboard()!
        let newer_local = "User's newer local Win32 clipboard copy";
        let local_seq = write_plain_text_without_origin(newer_local).expect("write local copy");
        let stale_baseline_seq = local_seq.wrapping_sub(1);
        let prepared_text = prepare_text_write(&sent_text_only, false).unwrap();
        apply_prepared_write_now(
            receiver_svc.hwnd as HWND,
            &receiver_svc.shared,
            &sent_text_only,
            false,
            PreparedClipboardWrite::Text(prepared_text),
            Some(PassiveRemoteGuard {
                baseline_seq: stale_baseline_seq,
                session: receiver_svc.shared.automatic_sync.session().unwrap(),
            }),
            None,
        )
        .expect("guarded passive write returns Ok without clobbering");
        assert_eq!(
            read_plain_text_now().unwrap().as_deref(),
            Some(newer_local),
            "Newer local OS clipboard sequence MUST NOT be clobbered by stale passive remote write"
        );

        receiver_svc.stop();
        sender.shutdown();
        receiver.shutdown();
    }

    #[test]
    fn set_hdrop_paths_rejects_empty_slice() {
        assert!(set_hdrop_paths(&[]).is_err());
        assert!(set_hdrop_paths(&[PathBuf::new()]).is_err());
    }

    #[tokio::test]
    async fn stop_notify_is_isolated_from_capture_wake() {
        let dir = tempdir().unwrap();
        let engine = start_isolated_engine(dir.path()).await;
        let state = make_test_state(engine.clone(), dir.path().join("staging"));
        assert!(!Arc::ptr_eq(&state.capture_wake, &state.stop_notify));

        let stop_wait = state.stop_notify.notified();
        tokio::pin!(stop_wait);
        stop_wait.as_mut().enable();

        // Waking capture_wake must NEVER wake delayed CF_HDROP's stop_notify waiter.
        state.capture_wake.notify_one();
        assert!(
            tokio::time::timeout(Duration::from_millis(30), &mut stop_wait)
                .await
                .is_err(),
            "capture_wake must not wake stop_notify"
        );

        state.stop_notify.notify_waiters();
        tokio::time::timeout(Duration::from_millis(100), stop_wait)
            .await
            .expect("stop_notify must wake immediately on shutdown");
        engine.shutdown();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn native_windows_passive_text_burst_leaves_the_second_clip_on_the_clipboard() {
        use windows_sys::Win32::UI::WindowsAndMessaging::SendMessageW;

        let _lock = win32_clipboard_test_mutex().lock().await;
        let Ok(_backup) = Win32ClipboardBackupGuard::capture() else {
            eprintln!("skipping native Win32 burst test: clipboard unavailable");
            return;
        };
        let dir = tempdir().unwrap();
        let engine = start_isolated_engine(dir.path()).await;
        let template = engine
            .capture_local_text("burst fixture".into(), None, None, &ClipboardProbe::default())
            .await
            .unwrap()
            .unwrap();
        let service = WindowsClipboardService::start(engine.clone(), dir.path().join("staging"))
            .expect("start Windows clipboard service");
        let session = service.shared.automatic_sync.session().unwrap();
        let baseline_seq = unsafe { GetClipboardSequenceNumber() };
        let origin = DeviceId::from_ed25519_pub(&[9; 32]);
        {
            let mut queue = lock_unpoisoned(&service.shared.write_queue);
            for (index, text) in ["First remote clip", "Second remote clip"].into_iter().enumerate() {
                let mut record = template.clone();
                record.id = Uuid::now_v7();
                record.origin_device_id = origin;
                record.updated_hlc =
                    HlcTimestamp::new(template.updated_hlc.physical_ms + 1, index as u32, origin);
                record.created_hlc = record.updated_hlc;
                record.representations[0].inline_data = Some(text.as_bytes().to_vec());
                record.representations[0].size_bytes = text.len() as u64;
                record.total_size_bytes = text.len() as u64;
                let prepared = PreparedClipboardWrite::Text(prepare_text_write(&record, false).unwrap());
                queue.push_back(QueuedWrite {
                    record,
                    plain_text_only: false,
                    prepared,
                    passive_remote: Some(PassiveRemoteGuard {
                        baseline_seq,
                        session: session.clone(),
                    }),
                    explicit_generation: None,
                    completion: None,
                });
            }
        }
        unsafe { SendMessageW(service.hwnd as HWND, WM_UNISYNC_WRITE, 0, 0); }
        assert_eq!(read_plain_text_now().unwrap().as_deref(), Some("Second remote clip"));
        service.stop();
        engine.shutdown();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn hidden_listener_survives_wm_close_power_resume_and_watchdog_recovery() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{IsWindow, IsWindowVisible, SendMessageW};

        let _lock = win32_clipboard_test_mutex().lock().await;
        let Ok(_backup) = Win32ClipboardBackupGuard::capture() else {
            eprintln!("skipping native Win32 background survival test: clipboard unavailable");
            return;
        };

        let dir = tempdir().unwrap();
        let engine = start_isolated_engine(dir.path()).await;
        let mut events = engine.subscribe();
        let svc = WindowsClipboardService::start(engine.clone(), dir.path().join("staging"))
            .expect("start WindowsClipboardService");

        let hwnd = svc.hwnd as HWND;
        assert!(!hwnd.is_null());
        assert_ne!(unsafe { IsWindow(hwnd) }, 0, "listener HWND must be valid");
        assert_eq!(
            unsafe { IsWindowVisible(hwnd) },
            0,
            "listener HWND must stay hidden"
        );
        assert!(svc.shared.listener_registered.load(Ordering::Acquire));

        // 1. External WM_CLOSE must be ignored while the service is running (never destroys HWND).
        unsafe {
            SendMessageW(hwnd, WM_CLOSE, 0, 0);
        }
        assert_ne!(
            unsafe { IsWindow(hwnd) },
            0,
            "external WM_CLOSE must not destroy background clipboard sink HWND"
        );

        // 2. Simulate sleep/resume + workstation unlock broadcasts.
        let power_res = unsafe { SendMessageW(hwnd, WM_POWERBROADCAST, PBT_APMRESUMESUSPEND, 0) };
        assert_eq!(power_res, 1, "WM_POWERBROADCAST should return TRUE (1)");
        unsafe {
            SendMessageW(hwnd, WM_WTSSESSION_CHANGE, WTS_SESSION_UNLOCK, 0);
        }
        assert!(svc.shared.listener_registered.load(Ordering::Acquire));

        // 3. Simulate a failed/dropped listener registration and verify WM_TIMER watchdog restores it.
        unsafe {
            RemoveClipboardFormatListener(hwnd);
        }
        svc.shared
            .listener_registered
            .store(false, Ordering::Release);
        unsafe {
            SendMessageW(hwnd, WM_TIMER, WATCHDOG_TIMER_ID, 0);
        }
        assert!(
            svc.shared.listener_registered.load(Ordering::Acquire),
            "watchdog timer must re-register AddClipboardFormatListener after failure"
        );

        // 4. Simulate a dropped PostMessageW(WM_UNISYNC_WRITE) by pushing directly to write_queue
        //    and verifying WM_TIMER drains it and completes the oneshot cleanly.
        let dev = engine.device_id();
        let hlc = HlcTimestamp::new(now_unix_ms(), 0, dev);
        let queued_text = "UniSync watchdog drained write";
        let queued_rec = PasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: dev,
            created_hlc: hlc,
            updated_hlc: hlc,
            primary_type: PasteType::Text,
            content_hash: [0x77; 32],
            representations: vec![PasteRepresentation {
                rep_type: PasteType::Text,
                mime_type: "text/plain; charset=utf-8".into(),
                inline_data: Some(queued_text.as_bytes().to_vec()),
                blob_ref: None,
                size_bytes: queued_text.len() as u64,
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
            total_size_bytes: queued_text.len() as u64,
            expires_at_ms: None,
            relay_seen: Vec::new(),
            otp_info: None,
        };
        let prepared = prepare_text_write(&queued_rec, true).unwrap();
        let before_cancelled_write = read_plain_text_now().unwrap();
        let (cancelled_tx, cancelled_rx) = oneshot::channel();
        drop(cancelled_rx);
        lock_unpoisoned(&svc.shared.write_queue).push_back(QueuedWrite {
            record: queued_rec.clone(),
            plain_text_only: true,
            prepared: PreparedClipboardWrite::Text(prepare_text_write(&queued_rec, true).unwrap()),
            passive_remote: None,
            explicit_generation: None,
            completion: Some(cancelled_tx),
        });
        unsafe {
            SendMessageW(hwnd, WM_TIMER, WATCHDOG_TIMER_ID, 0);
        }
        assert!(lock_unpoisoned(&svc.shared.write_queue).is_empty());
        assert_eq!(read_plain_text_now().unwrap(), before_cancelled_write);

        let (done_tx, done_rx) = oneshot::channel();
        lock_unpoisoned(&svc.shared.write_queue).push_back(QueuedWrite {
            record: queued_rec,
            plain_text_only: true,
            prepared: PreparedClipboardWrite::Text(prepared),
            passive_remote: None,
            explicit_generation: None,
            completion: Some(done_tx),
        });
        unsafe {
            SendMessageW(hwnd, WM_TIMER, WATCHDOG_TIMER_ID, 0);
        }
        tokio::time::timeout(Duration::from_secs(2), done_rx)
            .await
            .expect("watchdog must drain queued write")
            .expect("completion channel")
            .expect("queued write must succeed");
        assert_eq!(read_plain_text_now().unwrap().as_deref(), Some(queued_text));

        // 5. Verify live WM_CLIPBOARDUPDATE capture still works seamlessly after all recovery steps.
        let after_recovery = "UniSync post-recovery background capture";
        write_plain_text_without_origin(after_recovery).expect("write post-recovery text");
        let captured = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(EngineEvent::LocalPasteCaptured(rec)) = events.recv().await {
                    if rec.plain_text_preview().as_deref() == Some(after_recovery) {
                        return rec;
                    }
                }
            }
        })
        .await
        .expect("clipboard listener must continue capturing after WM_CLOSE/power/watchdog recovery");
        assert_eq!(captured.plain_text_preview().as_deref(), Some(after_recovery));

        svc.stop();
        engine.shutdown();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn clipboard_capture_survives_temporary_open_clipboard_lock_contention() {
        let _lock = win32_clipboard_test_mutex().lock().await;
        let Ok(_backup) = Win32ClipboardBackupGuard::capture() else {
            eprintln!("skipping native Win32 contention test: clipboard unavailable");
            return;
        };

        let dir = tempdir().unwrap();
        let engine = start_isolated_engine(dir.path()).await;
        let mut events = engine.subscribe();
        let svc = WindowsClipboardService::start(engine.clone(), dir.path().join("staging"))
            .expect("start WindowsClipboardService");

        let contended_text = "UniSync contended background clipboard copy";
        // Write the text and CloseClipboard so WM_CLIPBOARDUPDATE fires immediately, then
        // immediately re-acquire OpenClipboard for 260ms (longer than 60ms coalesce + 120ms
        // snapshot budget) so capture genuinely hits TransientContention and retries cleanly.
        let holder = std::thread::spawn(move || {
            {
                open_clipboard_with_retry_budget(ptr::null_mut(), Duration::from_millis(500))
                    .expect("open clipboard for contention write");
                let _guard = ClipboardCloseGuard;
                unsafe {
                    EmptyClipboard();
                }
                let wide: Vec<u16> = contended_text
                    .encode_utf16()
                    .chain(std::iter::once(0))
                    .collect();
                let bytes: Vec<u8> = wide.iter().flat_map(|u| u.to_le_bytes()).collect();
                set_global_bytes(CF_UNICODETEXT as u32, &bytes).expect("set contended text");
            }
            open_clipboard_with_retry_budget(ptr::null_mut(), Duration::from_millis(500))
                .expect("re-open clipboard to simulate transient lock contention");
            let _hold_guard = ClipboardCloseGuard;
            std::thread::sleep(Duration::from_millis(260));
        });

        let captured = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(EngineEvent::LocalPasteCaptured(rec)) = events.recv().await {
                    if rec.plain_text_preview().as_deref() == Some(contended_text) {
                        return rec;
                    }
                }
            }
        })
        .await
        .expect("clipboard watcher must recover and capture once lock contention ends");
        holder.join().expect("lock holder thread");
        assert_eq!(captured.plain_text_preview().as_deref(), Some(contended_text));

        svc.stop();
        engine.shutdown();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stop_with_pending_delayed_remote_file_exits_immediately_without_blocking() {
        let _lock = win32_clipboard_test_mutex().lock().await;
        let Ok(_backup) = Win32ClipboardBackupGuard::capture() else {
            return;
        };

        let dir = tempdir().unwrap();
        let engine = start_isolated_engine(dir.path()).await;
        let svc = WindowsClipboardService::start(engine.clone(), dir.path().join("staging"))
            .expect("start WindowsClipboardService");

        let dev = DeviceId::from_ed25519_pub(&[0x33; 32]);
        let hlc = HlcTimestamp::new(now_unix_ms(), 0, dev);
        let uncached_file = PasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: dev,
            created_hlc: hlc,
            updated_hlc: hlc,
            primary_type: PasteType::File,
            content_hash: [0x99; 32],
            representations: vec![PasteRepresentation {
                rep_type: PasteType::File,
                mime_type: "application/octet-stream".into(),
                inline_data: None,
                blob_ref: Some(BlobRef {
                    blob_hash: [0x99; 32],
                    total_size_bytes: 4096,
                    file_name: Some("uncached-remote.bin".into()),
                    image_width: None,
                    image_height: None,
                    thumbnail_bytes: None,
                    file_manifest: Vec::new(),
                }),
                size_bytes: 4096,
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
            total_size_bytes: 4096,
            expires_at_ms: None,
            relay_seen: Vec::new(),
            otp_info: None,
        };

        // Install delayed CF_HDROP for an unreachable remote file, then stop immediately.
        svc.enqueue_write_inner(uncached_file, false, false, None, None);
        tokio::time::sleep(Duration::from_millis(80)).await;
        let started = Instant::now();
        svc.stop();
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "stop() must not hang downloading delayed CF_HDROP in WM_RENDERALLFORMATS"
        );
        engine.shutdown();
    }

    #[tokio::test]
    async fn prepare_clipboard_write_hydrates_spilled_80kib_text_past_8kib_preview() {
        let dir = tempdir().unwrap();
        let engine = start_isolated_engine(dir.path()).await;
        let state = make_test_state(engine.clone(), dir.path().join("staging"));

        let large_text = "UniSync-Large-Text-Line-0123456789\n".repeat(2_400);
        assert!(large_text.len() > 80 * 1024);

        let record = engine
            .capture_local_text(large_text.clone(), None, None, &ClipboardProbe::default())
            .await
            .expect("capture large text")
            .expect("saved large text record");

        let text_rep = record
            .representations
            .iter()
            .find(|r| r.rep_type == PasteType::Text)
            .expect("text rep");
        assert!(
            text_rep.blob_ref.is_some(),
            "80 KiB text must spill to blob_ref in core"
        );
        assert!(
            text_rep
                .inline_data
                .as_ref()
                .is_some_and(|preview| preview.len() < large_text.len()),
            "spilled text should retain truncated inline preview"
        );

        let prepared = prepare_clipboard_write_async(&state, &record, false, false, true)
            .await
            .expect("spilled large text must hydrate cleanly for passive remote apply");
        match prepared {
            PreparedClipboardWrite::Text(tw) => {
                assert_eq!(tw.plain.as_deref(), Some(large_text.as_str()));
            }
            _ => panic!("expected PreparedClipboardWrite::Text"),
        }
        engine.shutdown();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn passive_remote_writer_skips_replicated_otp_while_explicit_writes_and_normal_text_work()
    {
        use unisync_protocol::{OtpChannel, OtpInfo};

        let dir = tempdir().unwrap();
        let engine = start_isolated_engine(dir.path()).await;
        // Enable OTP auto-copy in engine config to prove the generic passive RemotePaste path
        // STILL defers OTP items to the Desktop OTP worker instead of bypassing its eligibility
        // checks (work_safe, suppression, expiry, Paste Stack armed, etc.).
        let mut otp_cfg = engine.otp_config();
        otp_cfg.enabled = true;
        otp_cfg.auto_copy_incoming = true;
        engine.set_otp_config(otp_cfg).expect("enable otp config");
        let state = make_test_state(engine.clone(), dir.path().join("staging"));

        let remote_dev = DeviceId::from_ed25519_pub(&[0x55; 32]);
        let hlc = HlcTimestamp::new(now_unix_ms().saturating_add(5_000), 0, remote_dev);
        let otp_record = PasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: remote_dev,
            created_hlc: hlc,
            updated_hlc: hlc,
            primary_type: PasteType::Text,
            content_hash: [0x42; 32],
            representations: vec![PasteRepresentation {
                rep_type: PasteType::Text,
                mime_type: "text/plain; charset=utf-8".into(),
                inline_data: Some(b"482910".to_vec()),
                blob_ref: None,
                size_bytes: 6,
            }],
            source_app_id: None,
            source_app_name: Some("Messages".into()),
            is_code_snippet: false,
            code_language: None,
            color_info: None,
            is_pinned: false,
            is_deleted: false,
            tags: Vec::new(),
            ocr_text: None,
            url_title: None,
            total_size_bytes: 6,
            expires_at_ms: Some(now_unix_ms().saturating_add(600_000)),
            relay_seen: Vec::new(),
            otp_info: Some(OtpInfo {
                code: "482910".into(),
                normalized_code: "482910".into(),
                service_name: Some("GitHub".into()),
                domain_hint: Some("github.com".into()),
                channel: OtpChannel::Notification,
                sender_label: Some("GitHub".into()),
                confidence: 95,
                consumed_at_ms: None,
                badge_expires_at_ms: None,
            }),
        };

        // 1. Engine policy gate blocks replicated OTP items for passive remote delivery.
        assert_eq!(
            evaluate_engine_remote_policy(&state, &otp_record),
            RemotePastePolicyDecision::HistoryOnly {
                reason: "otp_handled_by_dedicated_worker"
            }
        );
        // Pre-prepare passive gate rejects OTP BEFORE touching clipboard, whereas explicit write
        // (`is_passive_remote == false`) prepares cleanly.
        assert!(
            prepare_clipboard_write_async(&state, &otp_record, false, false, true)
                .await
                .is_err(),
            "passive remote prepare must reject replicated OTP items"
        );
        assert!(
            prepare_clipboard_write_async(&state, &otp_record, false, false, false)
                .await
                .is_ok(),
            "explicit manual prepare for OTP record must remain allowed"
        );

        // Normal non-OTP remote text still passes policy and passive prepare cleanly.
        let mut normal_record = otp_record.clone();
        normal_record.id = Uuid::now_v7();
        normal_record.otp_info = None;
        normal_record.representations[0].inline_data = Some(b"Normal remote text".to_vec());
        normal_record.representations[0].size_bytes = 18;
        normal_record.total_size_bytes = 18;
        assert_eq!(
            evaluate_engine_remote_policy(&state, &normal_record),
            RemotePastePolicyDecision::ApplyToClipboard
        );
        assert!(
            prepare_clipboard_write_async(&state, &normal_record, false, false, true)
                .await
                .is_ok()
        );

        // 2. End-to-end Win32 clipboard verification (when desktop clipboard is available):
        let _lock = win32_clipboard_test_mutex().lock().await;
        let Ok(_backup) = Win32ClipboardBackupGuard::capture() else {
            engine.shutdown();
            return;
        };

        let sentinel = "UniSync H2 OTP passive-guard sentinel";
        let sentinel_seq = write_plain_text_without_origin(sentinel).expect("seed sentinel");

        let svc = WindowsClipboardService::start(engine.clone(), dir.path().join("staging"))
            .expect("start WindowsClipboardService");

        // Post-prepare commit gate (`apply_prepared_write_now` with `Some(PassiveRemoteGuard)`)
        // MUST skip OTP before OpenClipboard / EmptyClipboard and leave sentinel untouched.
        let prepared_otp = prepare_text_write(&otp_record, false).expect("prepare otp text");
        apply_prepared_write_now(
            svc.hwnd as HWND,
            &svc.shared,
            &otp_record,
            false,
            PreparedClipboardWrite::Text(prepared_otp),
            Some(PassiveRemoteGuard {
                baseline_seq: sentinel_seq,
                session: svc.shared.automatic_sync.session().unwrap(),
            }),
            None,
        )
        .expect("guarded passive OTP write returns Ok without clobbering");
        assert_eq!(
            read_plain_text_now().unwrap().as_deref(),
            Some(sentinel),
            "passive remote commit gate must never overwrite OS clipboard with replicated OTP"
        );

        // Live paired replication: a replicated OTP item must NOT be written by the generic
        // WindowsClipboardService RemotePaste handler even with otp_config.auto_copy_incoming=true.
        let peer_dir = tempdir().unwrap();
        let peer = start_isolated_engine(peer_dir.path()).await;
        let mut rx_events = engine.subscribe();
        let pin = peer
            .start_pairing_acceptor(unisync_protocol::PairingMode::Pin6, 120)
            .unwrap()
            .pin6
            .unwrap();
        engine
            .pair_with_pin(peer.local_quic_addr(), &pin)
            .await
            .expect("pair engines");
        tokio::time::sleep(Duration::from_millis(80)).await;

        let mut peer_otp_cfg = peer.otp_config();
        peer_otp_cfg.enabled = true;
        peer.set_otp_config(peer_otp_cfg)
            .expect("enable peer otp config");
        let sent_otp = peer
            .capture_otp(unisync_core::OtpCaptureInput {
                raw_text: "Your GitHub verification code is 482910. Expires in 5 minutes.".into(),
                title: Some("GitHub".into()),
                sender: Some("GitHub".into()),
                app_id: Some("com.apple.MobileSMS".into()),
                app_name: Some("Messages".into()),
                channel: OtpChannel::Notification,
                received_at_ms: now_unix_ms(),
            })
            .await
            .expect("capture peer otp")
            .expect("saved peer otp");
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(EngineEvent::RemotePasteReceived(rec)) = rx_events.recv().await {
                    if rec.id == sent_otp.id {
                        assert!(rec.otp_info.is_some());
                        return;
                    }
                }
            }
        })
        .await
        .expect("receiver received replicated OTP RemotePasteReceived event");
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(
            read_plain_text_now().unwrap().as_deref(),
            Some(sentinel),
            "WindowsClipboardService must NOT auto-write replicated OTP via RemotePasteReceived"
        );

        // Explicit manual write (`write_record_and_wait`, passive_remote == None) AND direct
        // `write_otp_to_clipboard` MUST still work with Windows ephemeral OTP privacy markers.
        svc.write_record_and_wait(sent_otp.clone(), false)
            .await
            .expect("explicit manual OTP PasteRecord write must succeed");
        {
            open_clipboard_with_retry(ptr::null_mut()).expect("open clipboard");
            let _guard = ClipboardCloseGuard;
            let fmts = formats();
            assert_eq!(read_unicode_text().as_deref(), Some("482910"));
            assert_ne!(unsafe { IsClipboardFormatAvailable(fmts.origin) }, 0);
            assert_eq!(read_dword_format(fmts.can_include_history), Some(0));
            assert_eq!(read_dword_format(fmts.can_upload_cloud), Some(0));
            assert_ne!(unsafe { IsClipboardFormatAvailable(fmts.exclude_monitor) }, 0);
        }

        write_otp_to_clipboard("739201").expect("direct write_otp_to_clipboard must succeed");
        assert_eq!(read_plain_text_now().unwrap().as_deref(), Some("739201"));

        svc.stop();
        peer.shutdown();
        engine.shutdown();
    }
}
