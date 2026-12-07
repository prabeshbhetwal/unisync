use crate::cf_html::{build_cf_html, parse_cf_html};
use crate::PlatformError;
use std::collections::VecDeque;
use std::ffi::OsString;
use std::mem::size_of;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::runtime::Handle;
use tracing::{debug, info, warn};
use unisync_core::{
    ClipboardProbe, EngineEvent, UniSyncEngine, ORIGIN_MARKER_WINDOWS,
};
use unisync_protocol::{DeviceId, PasteRecord, PasteType, PlatformKind};
use uuid::Uuid;
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HWND, LPARAM, LRESULT, POINT, WPARAM};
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
use windows_sys::Win32::System::Ole::{CF_DIB, CF_HDROP, CF_UNICODETEXT};
use windows_sys::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::Shell::{DragQueryFileW, DROPFILES, HDROP};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetForegroundWindow,
    GetMessageW, GetWindowThreadProcessId, PostMessageW, PostQuitMessage, SetWindowLongPtrW,
    TranslateMessage, GWLP_WNDPROC, MSG, WM_APP, WM_CLIPBOARDUPDATE, WM_RENDERALLFORMATS,
    WM_RENDERFORMAT,
};

/// Custom posted message asking the hidden HWND thread to write an item to the OS clipboard.
const WM_UNISYNC_WRITE: u32 = WM_APP + 1;
/// Custom posted message asking the hidden HWND thread to shut down cleanly.
const WM_UNISYNC_STOP: u32 = WM_APP + 2;

/// Cached registered clipboard format IDs.
struct RegisteredFormats {
    origin: u32,
    html: u32,
    rtf: u32,
    png: u32,
    exclude_monitor: u32,
    viewer_ignore: u32,
    can_include_history: u32,
}

static FORMATS: OnceLock<RegisteredFormats> = OnceLock::new();

fn formats() -> &'static RegisteredFormats {
    FORMATS.get_or_init(|| RegisteredFormats {
        origin: register_format(ORIGIN_MARKER_WINDOWS),
        html: register_format("HTML Format"),
        rtf: register_format("Rich Text Format"),
        png: register_format("PNG"),
        exclude_monitor: register_format("ExcludeClipboardContentFromMonitorProcessing"),
        viewer_ignore: register_format("Clipboard Viewer Ignore"),
        can_include_history: register_format("CanIncludeInClipboardHistory"),
    })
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

/// Pending delayed `CF_HDROP` descriptor fulfilled only when the user presses `Ctrl+V` (`WM_RENDERFORMAT`).
#[derive(Debug, Clone)]
struct DelayedFileOffer {
    item_id: Uuid,
    origin_device_id: DeviceId,
    blob_hash: [u8; 32],
    total_size_bytes: u64,
    file_name: String,
    staging_dir: PathBuf,
}

struct SharedHookState {
    engine: Arc<UniSyncEngine>,
    runtime: Handle,
    write_queue: Mutex<VecDeque<ClipboardWriteRequest>>,
    delayed_offer: Mutex<Option<DelayedFileOffer>>,
    last_seen_seq: AtomicU32,
    stop_flag: AtomicBool,
    staging_root: PathBuf,
}

static HOOK_STATE: Mutex<Option<Arc<SharedHookState>>> = Mutex::new(None);
static ORIG_WNDPROC: Mutex<isize> = Mutex::new(0);

/// Pure event-driven Windows clipboard monitor & writer backed by a hidden `STATIC` HWND.
pub struct WindowsClipboardService {
    hwnd: isize,
    shared: Arc<SharedHookState>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl WindowsClipboardService {
    /// Starts the Win32 `AddClipboardFormatListener` message loop and subscribes to `engine`
    /// so incoming remote clipboard records are automatically written to the Windows OS clipboard
    /// (with delayed `CF_HDROP` lazy rendering for remote files!).
    pub fn start(
        engine: Arc<UniSyncEngine>,
        staging_root: PathBuf,
    ) -> Result<Self, PlatformError> {
        std::fs::create_dir_all(&staging_root)?;
        let runtime = Handle::current();
        let initial_seq = unsafe { GetClipboardSequenceNumber() };

        let shared = Arc::new(SharedHookState {
            engine: engine.clone(),
            runtime: runtime.clone(),
            write_queue: Mutex::new(VecDeque::new()),
            delayed_offer: Mutex::new(None),
            last_seen_seq: AtomicU32::new(initial_seq),
            stop_flag: AtomicBool::new(false),
            staging_root,
        });

        *HOOK_STATE.lock().expect("hook state lock") = Some(shared.clone());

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

        // Subscribe to incoming remote pastes and forward them onto the HWND thread
        let mut events = engine.subscribe();
        let sub_shared = shared.clone();
        runtime.spawn(async move {
            loop {
                if sub_shared.stop_flag.load(Ordering::Relaxed) {
                    break;
                }
                match events.recv().await {
                    Ok(EngineEvent::RemotePasteReceived(record)) => {
                        sub_shared
                            .write_queue
                            .lock()
                            .expect("write queue lock")
                            .push_back(ClipboardWriteRequest {
                                record,
                                plain_text_only: false,
                            });
                        unsafe {
                            PostMessageW(hwnd as HWND, WM_UNISYNC_WRITE, 0, 0);
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    _ => {}
                }
            }
        });

        info!("WindowsClipboardService started (event-driven WM_CLIPBOARDUPDATE)");
        Ok(Self {
            hwnd,
            shared,
            thread: Some(thread),
        })
    }

    /// Writes any history record directly to the Windows clipboard (carrying `UniSyncOrigin` marker
    /// so UniSync never recaptures its own write).
    pub fn write_record(&self, record: PasteRecord, plain_text_only: bool) {
        self.shared
            .write_queue
            .lock()
            .expect("write queue lock")
            .push_back(ClipboardWriteRequest {
                record,
                plain_text_only,
            });
        unsafe {
            PostMessageW(self.hwnd as HWND, WM_UNISYNC_WRITE, 0, 0);
        }
    }

    pub fn stop(mut self) {
        self.shared.stop_flag.store(true, Ordering::SeqCst);
        unsafe {
            PostMessageW(self.hwnd as HWND, WM_UNISYNC_STOP, 0, 0);
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
        *HOOK_STATE.lock().expect("hook state lock") = None;
    }
}

impl Drop for WindowsClipboardService {
    fn drop(&mut self) {
        self.shared.stop_flag.store(true, Ordering::SeqCst);
        unsafe {
            PostMessageW(self.hwnd as HWND, WM_UNISYNC_STOP, 0, 0);
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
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

    // Subclass the hidden STATIC HWND so we receive WM_CLIPBOARDUPDATE and WM_RENDERFORMAT
    let orig = unsafe { SetWindowLongPtrW(hwnd, GWLP_WNDPROC, clipboard_wndproc as *const () as isize) };
    *ORIG_WNDPROC.lock().expect("wndproc lock") = orig;

    let added = unsafe { AddClipboardFormatListener(hwnd) };
    if added == 0 {
        let err = unsafe { GetLastError() };
        unsafe { DestroyWindow(hwnd) };
        let _ = ready_tx.send(Err(PlatformError::Win32 {
            api: "AddClipboardFormatListener",
            code: err,
        }));
        return;
    }

    let _ = ready_tx.send(Ok(hwnd as isize));

    let mut msg: MSG = unsafe { std::mem::zeroed() };
    while !shared.stop_flag.load(Ordering::Relaxed) {
        let rc = unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) };
        if rc <= 0 {
            break;
        }
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    unsafe {
        RemoveClipboardFormatListener(hwnd);
        DestroyWindow(hwnd);
    }
}

unsafe extern "system" fn clipboard_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CLIPBOARDUPDATE => {
            if let Some(state) = HOOK_STATE.lock().expect("hook lock").clone() {
                handle_clipboard_update(hwnd, state);
            }
            return 0;
        }
        WM_UNISYNC_WRITE => {
            if let Some(state) = HOOK_STATE.lock().expect("hook lock").clone() {
                drain_write_queue(hwnd, &state);
            }
            return 0;
        }
        WM_RENDERFORMAT => {
            if wparam as u32 == CF_HDROP as u32 {
                if let Some(state) = HOOK_STATE.lock().expect("hook lock").clone() {
                    fulfill_delayed_hdrop(&state);
                }
            }
            return 0;
        }
        WM_RENDERALLFORMATS => {
            if let Some(state) = HOOK_STATE.lock().expect("hook lock").clone() {
                if open_clipboard_with_retry(hwnd).is_ok() {
                    fulfill_delayed_hdrop(&state);
                    CloseClipboard();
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

    let orig = *ORIG_WNDPROC.lock().expect("wndproc lock");
    if orig != 0 {
        let proc_fn: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT =
            std::mem::transmute(orig);
        proc_fn(hwnd, msg, wparam, lparam)
    } else {
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

/// Opens the Win32 clipboard with exponential backoff (20 ms -> 200 ms, 1,000 ms total budget)
/// to survive contention with Office/Chrome/Electron apps locking the clipboard.
fn open_clipboard_with_retry(hwnd: HWND) -> Result<(), PlatformError> {
    let deadline = Instant::now() + Duration::from_millis(1000);
    let mut wait_ms = 20u64;
    loop {
        if unsafe { OpenClipboard(hwnd) } != 0 {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(PlatformError::ClipboardContention);
        }
        std::thread::sleep(Duration::from_millis(wait_ms));
        wait_ms = (wait_ms * 2).min(200);
    }
}

fn handle_clipboard_update(hwnd: HWND, state: Arc<SharedHookState>) {
    let seq_before = unsafe { GetClipboardSequenceNumber() };
    let prev = state.last_seen_seq.swap(seq_before, Ordering::SeqCst);
    if seq_before == prev {
        return;
    }

    let fmts = formats();
    // Fast pre-open origin marker check (avoids opening clipboard on our own writes!)
    if unsafe { IsClipboardFormatAvailable(fmts.origin) } != 0 {
        debug!("ignored clipboard update carrying UniSyncOrigin marker");
        return;
    }

    let source_app_name = resolve_source_app_name();
    let hwnd_raw = hwnd as isize;
    let runtime = state.runtime.clone();

    // Coalesce burst updates (60 ms) then read full multi-representation snapshot
    runtime.spawn(async move {
        tokio::time::sleep(Duration::from_millis(60)).await;
        let current_seq = unsafe { GetClipboardSequenceNumber() };
        if current_seq != seq_before {
            // A newer update superseded this one; let its handler capture the latest state.
            return;
        }

        let snap = tokio::task::spawn_blocking(move || {
            read_clipboard_snapshot(hwnd_raw as HWND, seq_before, source_app_name)
        })
        .await
        .ok()
        .and_then(|r| r.ok())
        .flatten();

        let Some(snap) = snap else {
            return;
        };

        // Dispatch captured payload to UniSyncEngine
        if !snap.files.is_empty() {
            let _ = state.engine.capture_local_files(snap.files, &snap.probe).await;
        } else if let Some((img_bytes, mime)) = snap.image {
            let _ = state
                .engine
                .capture_local_image(img_bytes, mime, None, None, None, &snap.probe)
                .await;
        } else if let Some(text) = snap.text {
            let _ = state
                .engine
                .capture_local_text(text, snap.html, snap.rtf, &snap.probe)
                .await;
        }
    });
}

struct CapturedSnapshot {
    probe: ClipboardProbe,
    text: Option<String>,
    html: Option<String>,
    rtf: Option<Vec<u8>>,
    image: Option<(Vec<u8>, String)>,
    files: Vec<PathBuf>,
}

fn read_clipboard_snapshot(
    hwnd: HWND,
    expected_seq: u32,
    source_app_name: Option<String>,
) -> Result<Option<CapturedSnapshot>, PlatformError> {
    open_clipboard_with_retry(hwnd)?;
    let _guard = ClipboardCloseGuard;

    let fmts = formats();
    let mut advertised = Vec::new();
    let mut win_can_include = None;

    let mut fmt = 0u32;
    loop {
        fmt = unsafe { EnumClipboardFormats(fmt) };
        if fmt == 0 {
            break;
        }
        if fmt == fmts.origin {
            advertised.push(ORIGIN_MARKER_WINDOWS.to_string());
        } else if fmt == fmts.exclude_monitor {
            advertised.push("ExcludeClipboardContentFromMonitorProcessing".to_string());
        } else if fmt == fmts.viewer_ignore {
            advertised.push("Clipboard Viewer Ignore".to_string());
        } else if fmt == fmts.can_include_history {
            win_can_include = read_dword_format(fmts.can_include_history).or(Some(0));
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

    // Fast bail-out if privacy/origin marker already excludes this item
    if probe
        .advertised_formats
        .iter()
        .any(|f| f == ORIGIN_MARKER_WINDOWS || f == "ExcludeClipboardContentFromMonitorProcessing" || f == "Clipboard Viewer Ignore")
        || probe.win_can_include_in_history == Some(0)
    {
        return Ok(None);
    }

    // 1. Files (CF_HDROP)
    let files = read_hdrop_files();

    // 2. Image (PNG preferred, then CF_DIB wrapped as BMP)
    let image = if files.is_empty() {
        if let Some(png) = read_raw_format(fmts.png) {
            Some((png, "image/png".to_string()))
        } else {
            read_dib_as_bmp().map(|bmp| (bmp, "image/bmp".to_string()))
        }
    } else {
        None
    };

    // 3. Multi-representation text (CF_UNICODETEXT + HTML Format + Rich Text Format)
    let text = read_unicode_text();
    let html = read_raw_format(fmts.html).and_then(|b| parse_cf_html(&b));
    let rtf = read_raw_format(fmts.rtf);

    // Torn-read guard: verify clipboard sequence did not change mid-read
    let seq_after = unsafe { GetClipboardSequenceNumber() };
    if seq_after != expected_seq {
        debug!("discarded torn clipboard snapshot ({expected_seq} -> {seq_after})");
        return Ok(None);
    }

    Ok(Some(CapturedSnapshot {
        probe,
        text,
        html,
        rtf,
        image,
        files,
    }))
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

fn read_raw_format(fmt: u32) -> Option<Vec<u8>> {
    if unsafe { IsClipboardFormatAvailable(fmt) } == 0 {
        return None;
    }
    let handle = unsafe { GetClipboardData(fmt) };
    if handle.is_null() {
        return None;
    }
    let size = unsafe { GlobalSize(handle) };
    if size == 0 {
        return None;
    }
    let ptr = unsafe { GlobalLock(handle) };
    if ptr.is_null() {
        return None;
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, size).to_vec() };
    unsafe {
        GlobalUnlock(handle);
    }
    Some(bytes)
}

fn read_dword_format(fmt: u32) -> Option<u32> {
    let bytes = read_raw_format(fmt)?;
    if bytes.len() < 4 {
        return None;
    }
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn read_unicode_text() -> Option<String> {
    let raw = read_raw_format(CF_UNICODETEXT as u32)?;
    if raw.len() < 2 {
        return None;
    }
    let u16s: Vec<u16> = raw
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|&ch| ch != 0)
        .collect();
    if u16s.is_empty() {
        return None;
    }
    Some(String::from_utf16_lossy(&u16s))
}

fn read_hdrop_files() -> Vec<PathBuf> {
    if unsafe { IsClipboardFormatAvailable(CF_HDROP as u32) } == 0 {
        return Vec::new();
    }
    let handle = unsafe { GetClipboardData(CF_HDROP as u32) };
    if handle.is_null() {
        return Vec::new();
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
    paths
}

fn read_dib_as_bmp() -> Option<Vec<u8>> {
    let dib = read_raw_format(CF_DIB as u32)?;
    if dib.len() < 40 {
        return None;
    }
    let header_size = u32::from_le_bytes([dib[0], dib[1], dib[2], dib[3]]);
    let bpp = u16::from_le_bytes([dib[14], dib[15]]);
    let colors_used = u32::from_le_bytes([dib[32], dib[33], dib[34], dib[35]]);
    let palette_entries = if colors_used > 0 {
        colors_used
    } else if bpp <= 8 {
        1u32 << bpp
    } else {
        0
    };
    let pixel_offset = 14 + header_size + palette_entries * 4;
    let file_size = 14u32.saturating_add(dib.len() as u32);

    let mut bmp = Vec::with_capacity(14 + dib.len());
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&file_size.to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    bmp.extend_from_slice(&pixel_offset.to_le_bytes());
    bmp.extend_from_slice(&dib);
    Some(bmp)
}

fn resolve_source_app_name() -> Option<String> {
    let owner = unsafe {
        let o = GetClipboardOwner();
        if !o.is_null() {
            o
        } else {
            GetForegroundWindow()
        }
    };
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
    while let Some(req) = state.write_queue.lock().expect("queue lock").pop_front() {
        if let Err(e) = write_record_now(hwnd, state, &req) {
            warn!("failed writing remote/history item to Windows clipboard: {e}");
        }
    }
}

fn write_record_now(
    hwnd: HWND,
    state: &SharedHookState,
    req: &ClipboardWriteRequest,
) -> Result<(), PlatformError> {
    open_clipboard_with_retry(hwnd)?;
    let _guard = ClipboardCloseGuard;

    unsafe {
        EmptyClipboard();
    }

    let fmts = formats();
    // Always tag UniSync's write with `UniSyncOrigin` so WM_CLIPBOARDUPDATE ignores our own write!
    set_global_bytes(fmts.origin, b"unisync")?;

    let rec = &req.record;

    // File record: register DELAYED `CF_HDROP` (`SetClipboardData(CF_HDROP, NULL)`) so zero bytes
    // download over LAN/Tailscale/iroh until the user actually presses Ctrl+V!
    if !req.plain_text_only && rec.primary_type == PasteType::File {
        if let Some(bref) = rec.representations.iter().find_map(|r| r.blob_ref.as_ref()) {
            let file_name = bref
                .file_name
                .clone()
                .or_else(|| bref.file_manifest.first().map(|e| e.relative_path.clone()))
                .unwrap_or_else(|| format!("unisync-{}.bin", rec.id));
            *state.delayed_offer.lock().expect("delayed offer lock") = Some(DelayedFileOffer {
                item_id: rec.id,
                origin_device_id: rec.origin_device_id,
                blob_hash: bref.blob_hash,
                total_size_bytes: bref.total_size_bytes,
                file_name,
                staging_dir: state.staging_root.join(rec.id.to_string()),
            });
            // Passing NULL activates Win32 delayed rendering -> Windows sends WM_RENDERFORMAT on paste!
            unsafe {
                SetClipboardData(CF_HDROP as u32, ptr::null_mut());
            }
            state
                .last_seen_seq
                .store(unsafe { GetClipboardSequenceNumber() }, Ordering::SeqCst);
            return Ok(());
        }
    }

    // Clear any stale delayed offer
    *state.delayed_offer.lock().expect("delayed offer lock") = None;

    // Image record
    if !req.plain_text_only && rec.primary_type == PasteType::Image {
        if let Some(bref) = rec.representations.iter().find_map(|r| r.blob_ref.as_ref()) {
            let eng = state.engine.clone();
            let id = rec.id;
            let hash = bref.blob_hash;
            let size = bref.total_size_bytes;
            let origin = rec.origin_device_id;
            if let Ok(bytes) = state
                .runtime
                .block_on(async move { eng.pull_remote_blob(id, hash, size, Some(origin)).await })
            {
                let _ = set_global_bytes(fmts.png, &bytes);
            }
        }
    }

    // Plain text / HTML / RTF multi-representation write
    if let Some(plain) = rec.plain_text_preview() {
        let wide: Vec<u16> = plain.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes: Vec<u8> = wide.iter().flat_map(|u| u.to_le_bytes()).collect();
        set_global_bytes(CF_UNICODETEXT as u32, &bytes)?;
    }
    if !req.plain_text_only {
        for rep in &rec.representations {
            if rep.rep_type == PasteType::Html {
                if let Some(html_bytes) = &rep.inline_data {
                    if let Ok(s) = std::str::from_utf8(html_bytes) {
                        let cf = build_cf_html(s);
                        let _ = set_global_bytes(fmts.html, &cf);
                    }
                }
            } else if rep.rep_type == PasteType::Rtf {
                if let Some(rtf_bytes) = &rep.inline_data {
                    let _ = set_global_bytes(fmts.rtf, rtf_bytes);
                }
            }
        }
    }

    state
        .last_seen_seq
        .store(unsafe { GetClipboardSequenceNumber() }, Ordering::SeqCst);
    Ok(())
}

/// Triggered lazily by Windows (`WM_RENDERFORMAT` for `CF_HDROP`) ONLY when the user presses Ctrl+V!
/// Streams the file directly to disk in constant RAM via `pull_remote_blob_to_path` so arbitrarily
/// large files never exhaust memory.
fn fulfill_delayed_hdrop(state: &SharedHookState) {
    let offer = state.delayed_offer.lock().expect("delayed offer lock").clone();
    let Some(offer) = offer else {
        return;
    };

    if std::fs::create_dir_all(&offer.staging_dir).is_err() {
        return;
    }
    let staged_file = offer.staging_dir.join(&offer.file_name);
    let dest_clone = staged_file.clone();

    let eng = state.engine.clone();
    let pull_res = state.runtime.block_on(async move {
        eng.pull_remote_blob_to_path(
            offer.item_id,
            offer.blob_hash,
            offer.total_size_bytes,
            Some(offer.origin_device_id),
            dest_clone,
        )
        .await
    });

    if let Err(e) = pull_res {
        warn!("delayed CF_HDROP lazy pull failed for {}: {e}", offer.item_id);
        return;
    }

    if let Err(e) = set_hdrop_paths(&[staged_file]) {
        warn!("failed setting CF_HDROP global memory: {e}");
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
            return Err(PlatformError::Win32 {
                api: "GlobalLock",
                code: GetLastError(),
            });
        }
        ptr::copy_nonoverlapping(data.as_ptr(), dst as *mut u8, data.len());
        GlobalUnlock(hmem);
        if SetClipboardData(fmt, hmem).is_null() {
            return Err(PlatformError::Win32 {
                api: "SetClipboardData",
                code: GetLastError(),
            });
        }
    }
    Ok(())
}

fn set_hdrop_paths(paths: &[PathBuf]) -> Result<(), PlatformError> {
    let mut wide_list: Vec<u16> = Vec::new();
    for p in paths {
        wide_list.extend(p.as_os_str().encode_wide());
        wide_list.push(0);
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

    #[test]
    fn win32_formats_register_cleanly() {
        let f = formats();
        assert_ne!(f.origin, 0);
        assert_ne!(f.html, 0);
        assert_ne!(f.rtf, 0);
        assert_ne!(f.png, 0);
        assert_ne!(f.exclude_monitor, 0);
        assert_ne!(f.can_include_history, 0);
    }
}
