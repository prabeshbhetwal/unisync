//! Windows 3-tier text caret & cursor anchor resolution for the Quick Copied Stack.
//!
//! Tier 1: Dedicated lazy STA worker thread holding a cached `IUIAutomation` instance
//!         queried over a bounded channel with a strict `12ms` wall-clock cap (skipping
//!         immediately if a previous slow-app COM call is still in flight).
//! Tier 2: Win32 `GetGUIThreadInfo` (`hwndCaret` + non-empty `rcCaret` mapped via
//!         `ClientToScreen`).
//! Tier 3: Universal fallback to `GetCursorPos` with DPI-scaled cursor tail clearance.

use crate::PlatformError;
use serde::Serialize;
use std::time::Duration;

/// Hard wall-clock timeout for UI Automation caret lookup so frozen/slow apps never stall
/// `0ms` overlay summons.
pub const DEFAULT_CARET_TIMEOUT: Duration = Duration::from_millis(12);

/// Maximum plausible logical caret height before scaling (`200px` at 1.0× DPI).
const MAX_CARET_LOGICAL_HEIGHT: f64 = 200.0;
/// Logical cursor tail clearance below the pointer tip (`16px` at 1.0× DPI).
#[cfg(any(windows, test))]
const CURSOR_TAIL_LOGICAL_CLEARANCE: f64 = 16.0;
/// Sanity clamp bound for floating-point UIA coordinates before `i32` conversion.
#[cfg(any(windows, test))]
const MAX_ABS_SCREEN_COORD: f64 = 1_000_000.0;

/// Which Windows positioning tier produced a [`WindowsAnchorRect`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CaretAnchorSource {
    UiAutomation,
    Win32Caret,
    Cursor,
}

/// Physical-pixel screen rectangle describing the live text caret or mouse pointer anchor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct WindowsAnchorRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub source: CaretAnchorSource,
}

/// Validates a candidate caret rectangle `(x, y, width, height)` in physical screen pixels.
///
/// Rejects:
/// - Degenerate `(0, 0)` origin rects emitted by uninitialized accessibility trees
/// - Negative widths (`width < 0`; zero-width vertical insertion bars are allowed)
/// - Non-positive heights (`height <= 0`)
/// - Implausibly tall heights (`height > (200.0 * scale_factor.max(1.0)).round() as i32`)
/// - Rects completely outside `window_bounds` (provided as `(left, top, right, bottom)` in
///   physical screen coordinates, matching Win32 `GetWindowRect`)
pub fn is_valid_caret_rect(
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    scale_factor: f64,
    window_bounds: Option<(i32, i32, i32, i32)>,
) -> bool {
    if x == 0 && y == 0 {
        return false;
    }
    if width < 0 || height <= 0 {
        return false;
    }

    let safe_scale = if scale_factor.is_finite() {
        scale_factor.max(1.0)
    } else {
        1.0
    };
    let max_height = (MAX_CARET_LOGICAL_HEIGHT * safe_scale).round() as i32;
    if height > max_height {
        return false;
    }

    if let Some((left, top, right, bottom)) = window_bounds {
        let wl = left as i64;
        let wt = top as i64;
        let wr = right as i64;
        let wb = bottom as i64;
        if wr <= wl || wb <= wt {
            return false;
        }

        let cx1 = x as i64;
        let cy1 = y as i64;
        let cx2 = cx1 + width as i64;
        let cy2 = cy1 + height as i64;

        let outside_x = if width == 0 {
            cx1 < wl || cx1 > wr
        } else {
            cx2 <= wl || cx1 >= wr
        };
        let outside_y = cy2 <= wt || cy1 >= wb;
        if outside_x || outside_y {
            return false;
        }
    }

    true
}

#[cfg(any(windows, test))]
pub(crate) fn f64_rect_to_i32(
    left: f64,
    top: f64,
    width: f64,
    height: f64,
) -> Option<(i32, i32, i32, i32)> {
    let vals = [left, top, width, height];
    if vals
        .iter()
        .any(|v| !v.is_finite() || v.abs() > MAX_ABS_SCREEN_COORD)
    {
        return None;
    }
    Some((
        left.round() as i32,
        top.round() as i32,
        width.round() as i32,
        height.round() as i32,
    ))
}

#[cfg(any(windows, test))]
pub(crate) fn cursor_rect_from_point(x: i32, y: i32, scale_factor: f64) -> WindowsAnchorRect {
    let safe_scale = if scale_factor.is_finite() {
        scale_factor.max(1.0)
    } else {
        1.0
    };
    let clearance = (CURSOR_TAIL_LOGICAL_CLEARANCE * safe_scale)
        .round()
        .max(1.0) as i32;
    WindowsAnchorRect {
        x,
        y,
        width: 1,
        height: clearance,
        source: CaretAnchorSource::Cursor,
    }
}

#[cfg(windows)]
mod win_impl {
    use super::*;
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::ptr;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{mpsc, Arc, OnceLock};
    use tracing::debug;
    use windows::core::BOOL;
    use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, S_FALSE, S_OK};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED, SAFEARRAY,
    };
    use windows::Win32::System::Ole::{
        SafeArrayAccessData, SafeArrayDestroy, SafeArrayGetDim, SafeArrayGetElemsize,
        SafeArrayGetLBound, SafeArrayGetUBound, SafeArrayUnaccessData,
    };
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, CUIAutomation8, IUIAutomation, IUIAutomationTextPattern,
        IUIAutomationTextPattern2, IUIAutomationTextRange, UIA_TextPattern2Id, UIA_TextPatternId,
    };
    use windows_sys::Win32::Foundation::{HWND, POINT, RECT, S_OK as SYS_S_OK};
    use windows_sys::Win32::Graphics::Gdi::{
        ClientToScreen, MonitorFromPoint, MonitorFromWindow, MONITOR_DEFAULTTONEAREST,
    };
    use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetGUIThreadInfo, GetWindowRect, GetWindowThreadProcessId,
        GUITHREADINFO,
    };

    type RawUiaRect = (f64, f64, f64, f64);

    struct UiaRequest {
        reply: mpsc::SyncSender<Option<RawUiaRect>>,
    }

    struct UiaWorkerHandle {
        tx: mpsc::SyncSender<UiaRequest>,
        in_flight: Arc<AtomicBool>,
    }

    struct InFlightGuard(Arc<AtomicBool>);

    impl Drop for InFlightGuard {
        fn drop(&mut self) {
            self.0.store(false, Ordering::Release);
        }
    }

    struct ComStaGuard {
        should_uninit: bool,
    }

    impl Drop for ComStaGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                unsafe {
                    CoUninitialize();
                }
            }
        }
    }

    struct SafeArrayGuard(*mut SAFEARRAY);

    impl Drop for SafeArrayGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                let _ = unsafe { SafeArrayDestroy(self.0) };
            }
        }
    }

    struct SafeArrayAccessGuard(*mut SAFEARRAY);

    impl Drop for SafeArrayAccessGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                let _ = unsafe { SafeArrayUnaccessData(self.0) };
            }
        }
    }

    static UIA_WORKER: OnceLock<Option<UiaWorkerHandle>> = OnceLock::new();

    fn get_or_spawn_uia_worker() -> Option<&'static UiaWorkerHandle> {
        UIA_WORKER
            .get_or_init(|| {
                let (tx, rx) = mpsc::sync_channel::<UiaRequest>(1);
                let in_flight = Arc::new(AtomicBool::new(false));
                let worker_in_flight = Arc::clone(&in_flight);

                let spawned = std::thread::Builder::new()
                    .name("unisync-win-uia-caret".to_string())
                    .spawn(move || run_uia_sta_worker(rx, worker_in_flight));

                match spawned {
                    Ok(_) => Some(UiaWorkerHandle { tx, in_flight }),
                    Err(err) => {
                        debug!(error = %err, "failed to spawn Windows UIA STA caret worker");
                        None
                    }
                }
            })
            .as_ref()
    }

    fn run_uia_sta_worker(rx: mpsc::Receiver<UiaRequest>, in_flight: Arc<AtomicBool>) {
        let init_hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let should_uninit = init_hr == S_OK || init_hr == S_FALSE;
        if !should_uninit && init_hr != RPC_E_CHANGED_MODE {
            debug!(
                hresult = format_args!("0x{:08X}", init_hr.0 as u32),
                "CoInitializeEx(STA) failed for UIA caret worker"
            );
            while let Ok(req) = rx.recv() {
                let _guard = InFlightGuard(Arc::clone(&in_flight));
                let _ = req.reply.try_send(None);
            }
            return;
        }
        let _com_guard = ComStaGuard { should_uninit };

        let automation: Option<IUIAutomation> = unsafe {
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)
                .or_else(|_| CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER))
                .ok()
        };

        // Keep `automation` scoped strictly inside the STA lifetime so all COM interfaces
        // release BEFORE `ComStaGuard::drop` calls `CoUninitialize`.
        {
            let automation = automation;
            while let Ok(req) = rx.recv() {
                let _guard = InFlightGuard(Arc::clone(&in_flight));
                let rect = automation.as_ref().and_then(query_focused_caret_uia);
                let _ = req.reply.try_send(rect);
            }
        }
    }

    fn extract_first_bounding_rect(range: &IUIAutomationTextRange) -> Option<RawUiaRect> {
        let sa = unsafe { range.GetBoundingRectangles() }.ok()?;
        if sa.is_null() {
            return None;
        }
        let _destroy_guard = SafeArrayGuard(sa);

        if unsafe { SafeArrayGetDim(sa) } != 1 {
            return None;
        }
        if unsafe { SafeArrayGetElemsize(sa) } as usize != size_of::<f64>() {
            return None;
        }

        let lbound = unsafe { SafeArrayGetLBound(sa, 1) }.ok()?;
        let ubound = unsafe { SafeArrayGetUBound(sa, 1) }.ok()?;
        if ubound < lbound {
            return None;
        }
        let count = (ubound as i64 - lbound as i64 + 1) as usize;
        if count < 4 {
            return None;
        }

        let mut data_ptr: *mut c_void = ptr::null_mut();
        unsafe { SafeArrayAccessData(sa, &mut data_ptr) }.ok()?;
        let _access_guard = SafeArrayAccessGuard(sa);
        if data_ptr.is_null() {
            return None;
        }

        let slice = unsafe { std::slice::from_raw_parts(data_ptr as *const f64, count) };
        Some((slice[0], slice[1], slice[2], slice[3]))
    }

    fn query_focused_caret_uia(uia: &IUIAutomation) -> Option<RawUiaRect> {
        let focused = unsafe { uia.GetFocusedElement() }.ok()?;

        let mut inactive_caret_fallback: Option<RawUiaRect> = None;

        if let Ok(text_pattern2) =
            unsafe { focused.GetCurrentPatternAs::<IUIAutomationTextPattern2>(UIA_TextPattern2Id) }
        {
            let mut is_active = BOOL(0);
            if let Ok(range) = unsafe { text_pattern2.GetCaretRange(&mut is_active) } {
                if let Some(rect) = extract_first_bounding_rect(&range) {
                    if is_active.as_bool() {
                        return Some(rect);
                    }
                    inactive_caret_fallback = Some(rect);
                }
            }
        }

        if let Ok(text_pattern) =
            unsafe { focused.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId) }
        {
            if let Ok(selection) = unsafe { text_pattern.GetSelection() } {
                let len = unsafe { selection.Length() }.unwrap_or(0);
                if len > 0 {
                    if let Ok(range) = unsafe { selection.GetElement(0) } {
                        if let Some(rect) = extract_first_bounding_rect(&range) {
                            return Some(rect);
                        }
                    }
                }
            }
        }

        inactive_caret_fallback
    }

    fn query_uia_caret_with_timeout(timeout: Duration) -> Option<RawUiaRect> {
        if timeout.is_zero() {
            return None;
        }
        let worker = get_or_spawn_uia_worker()?;
        if worker
            .in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            // A prior UIA call against a slow/frozen window is still in flight; skip immediately.
            return None;
        }

        let (reply_tx, reply_rx) = mpsc::sync_channel::<Option<RawUiaRect>>(1);
        if worker.tx.try_send(UiaRequest { reply: reply_tx }).is_err() {
            worker.in_flight.store(false, Ordering::Release);
            return None;
        }

        reply_rx.recv_timeout(timeout).unwrap_or_default()
    }

    fn query_win32_gui_thread_caret(fg: HWND) -> Option<(i32, i32, i32, i32)> {
        if fg.is_null() {
            return None;
        }
        let tid = unsafe { GetWindowThreadProcessId(fg, ptr::null_mut()) };
        if tid == 0 {
            return None;
        }

        let mut gti: GUITHREADINFO = unsafe { std::mem::zeroed() };
        gti.cbSize = size_of::<GUITHREADINFO>() as u32;
        if unsafe { GetGUIThreadInfo(tid, &mut gti) } == 0 {
            return None;
        }
        if gti.hwndCaret.is_null() {
            return None;
        }

        let rc = gti.rcCaret;
        if rc.right <= rc.left || rc.bottom <= rc.top {
            return None;
        }

        let mut top_left = POINT {
            x: rc.left,
            y: rc.top,
        };
        let mut bottom_right = POINT {
            x: rc.right,
            y: rc.bottom,
        };
        if unsafe { ClientToScreen(gti.hwndCaret, &mut top_left) } == 0 {
            return None;
        }
        if unsafe { ClientToScreen(gti.hwndCaret, &mut bottom_right) } == 0 {
            return None;
        }

        let x = top_left.x.min(bottom_right.x);
        let y = top_left.y.min(bottom_right.y);
        let width = bottom_right.x.saturating_sub(top_left.x).saturating_abs();
        let height = bottom_right.y.saturating_sub(top_left.y).saturating_abs();
        Some((x, y, width, height))
    }

    fn get_window_bounds(hwnd: HWND) -> Option<(i32, i32, i32, i32)> {
        if hwnd.is_null() {
            return None;
        }
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        if unsafe { GetWindowRect(hwnd, &mut rect) } != 0
            && rect.right > rect.left
            && rect.bottom > rect.top
        {
            Some((rect.left, rect.top, rect.right, rect.bottom))
        } else {
            None
        }
    }

    fn scale_for_monitor(hmon: windows_sys::Win32::Graphics::Gdi::HMONITOR) -> Option<f64> {
        if hmon.is_null() {
            return None;
        }
        let mut dpi_x = 0u32;
        let mut dpi_y = 0u32;
        let hr = unsafe { GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) };
        if hr == SYS_S_OK && dpi_y >= 96 {
            Some(dpi_y as f64 / 96.0)
        } else {
            None
        }
    }

    fn scale_for_hwnd(hwnd: HWND) -> f64 {
        if !hwnd.is_null() {
            let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
            if let Some(scale) = scale_for_monitor(hmon) {
                return scale;
            }
            let dpi = unsafe { GetDpiForWindow(hwnd) };
            if dpi >= 96 {
                return dpi as f64 / 96.0;
            }
        }
        1.0
    }

    fn scale_for_point(x: i32, y: i32) -> f64 {
        let hmon = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) };
        scale_for_monitor(hmon).unwrap_or(1.0)
    }

    pub fn get_caret_screen_rect_impl(timeout: Duration) -> Option<WindowsAnchorRect> {
        let fg = unsafe { GetForegroundWindow() };
        let window_bounds = get_window_bounds(fg);
        let scale = scale_for_hwnd(fg);

        // Tier 1: STA IUIAutomation (bounded timeout; never stalls hotkey thread).
        if let Some((left, top, width, height)) = query_uia_caret_with_timeout(timeout) {
            if let Some((x, y, w, h)) = f64_rect_to_i32(left, top, width, height) {
                if is_valid_caret_rect(x, y, w, h, scale, window_bounds) {
                    return Some(WindowsAnchorRect {
                        x,
                        y,
                        width: w,
                        height: h,
                        source: CaretAnchorSource::UiAutomation,
                    });
                }
            }
        }

        // Tier 2: Classic Win32 GetGUIThreadInfo caret.
        if let Some((x, y, w, h)) = query_win32_gui_thread_caret(fg) {
            if is_valid_caret_rect(x, y, w, h, scale, window_bounds) {
                return Some(WindowsAnchorRect {
                    x,
                    y,
                    width: w,
                    height: h,
                    source: CaretAnchorSource::Win32Caret,
                });
            }
        }

        None
    }

    pub fn get_caret_or_cursor_rect_impl() -> Result<WindowsAnchorRect, PlatformError> {
        if let Some(caret) = get_caret_screen_rect_impl(DEFAULT_CARET_TIMEOUT) {
            return Ok(caret);
        }
        let (x, y) = crate::input::get_cursor_screen_pos()?;
        let scale = scale_for_point(x, y);
        Ok(cursor_rect_from_point(x, y, scale))
    }
}

/// Queries the active Windows text caret rectangle in physical screen pixels using:
/// 1. Dedicated STA `IUIAutomation` worker (`TextPattern2::GetCaretRange` -> `TextPattern::GetSelection`),
///    bounded strictly by `timeout`.
/// 2. Win32 `GetGUIThreadInfo` (`hwndCaret` + `ClientToScreen`).
///
/// Returns `None` if no valid caret rect is available within `timeout`.
pub fn get_caret_screen_rect(timeout: Duration) -> Option<WindowsAnchorRect> {
    #[cfg(windows)]
    {
        win_impl::get_caret_screen_rect_impl(timeout)
    }
    #[cfg(not(windows))]
    {
        let _ = timeout;
        None
    }
}

/// Resolves the best anchor rectangle in physical screen pixels using the 3-tier cascade:
/// STA `IUIAutomation` (12ms cap) -> Win32 `GetGUIThreadInfo` -> `GetCursorPos` fallback
/// with DPI-scaled cursor tail clearance (`~16 * scale`).
pub fn get_caret_or_cursor_rect() -> Result<WindowsAnchorRect, PlatformError> {
    #[cfg(windows)]
    {
        win_impl::get_caret_or_cursor_rect_impl()
    }
    #[cfg(not(windows))]
    {
        Err(PlatformError::Other(
            "Windows caret/cursor anchor resolution is only supported on Windows".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_caret_rect_accepts_typical_and_negative_multimonitor_coords() {
        assert!(is_valid_caret_rect(
            420,
            310,
            2,
            20,
            1.0,
            Some((100, 100, 1200, 900))
        ));
        // Zero-width vertical insertion bar is valid in UIA.
        assert!(is_valid_caret_rect(
            420,
            310,
            0,
            22,
            1.0,
            Some((100, 100, 1200, 900))
        ));
        // x == 0 with non-zero y is NOT degenerate (0, 0).
        assert!(is_valid_caret_rect(0, 140, 2, 18, 1.0, None));
        // Secondary monitor to the left and above primary uses negative coordinates.
        assert!(is_valid_caret_rect(
            -1400,
            -320,
            2,
            24,
            1.5,
            Some((-1920, -1080, 0, 0))
        ));
    }

    #[test]
    fn valid_caret_rect_rejects_degenerate_origin_and_bad_dimensions() {
        assert!(!is_valid_caret_rect(0, 0, 2, 18, 1.0, None));
        assert!(!is_valid_caret_rect(0, 0, 0, 20, 1.5, None));
        assert!(!is_valid_caret_rect(300, 200, -1, 18, 1.0, None));
        assert!(!is_valid_caret_rect(300, 200, 2, 0, 1.0, None));
        assert!(!is_valid_caret_rect(300, 200, 2, -16, 1.0, None));
    }

    #[test]
    fn valid_caret_rect_enforces_dpi_scaled_height_cap() {
        // 1.0x -> max height = 200
        assert!(is_valid_caret_rect(300, 200, 2, 200, 1.0, None));
        assert!(!is_valid_caret_rect(300, 200, 2, 201, 1.0, None));

        // 1.75x -> max height = 350
        assert!(is_valid_caret_rect(300, 200, 2, 350, 1.75, None));
        assert!(!is_valid_caret_rect(300, 200, 2, 351, 1.75, None));

        // Sub-1.0 or non-finite scales clamp safely to 1.0 (max height = 200).
        assert!(is_valid_caret_rect(300, 200, 2, 200, 0.5, None));
        assert!(!is_valid_caret_rect(300, 200, 2, 201, 0.5, None));
        assert!(is_valid_caret_rect(300, 200, 2, 200, f64::NAN, None));
        assert!(!is_valid_caret_rect(300, 200, 2, 201, f64::INFINITY, None));
    }

    #[test]
    fn valid_caret_rect_rejects_rects_completely_outside_window_bounds() {
        let bounds = Some((100, 100, 900, 700));
        // Completely left, right, above, below
        assert!(!is_valid_caret_rect(80, 300, 10, 20, 1.0, bounds));
        assert!(!is_valid_caret_rect(900, 300, 4, 20, 1.0, bounds));
        assert!(!is_valid_caret_rect(400, 70, 2, 20, 1.0, bounds));
        assert!(!is_valid_caret_rect(400, 700, 2, 20, 1.0, bounds));
        // Zero-width caret strictly outside left/right edges
        assert!(!is_valid_caret_rect(99, 300, 0, 20, 1.0, bounds));
        assert!(!is_valid_caret_rect(901, 300, 0, 20, 1.0, bounds));
        // Zero-width caret right on window boundary is still touching
        assert!(is_valid_caret_rect(100, 300, 0, 20, 1.0, bounds));
        // Partial overlap at right edge is NOT completely outside
        assert!(is_valid_caret_rect(898, 300, 6, 20, 1.0, bounds));
        // Degenerate empty window bounds reject
        assert!(!is_valid_caret_rect(
            100,
            100,
            2,
            20,
            1.0,
            Some((100, 100, 100, 700))
        ));
    }

    #[test]
    fn f64_rect_conversion_rejects_non_finite_and_extreme_coords() {
        assert_eq!(
            f64_rect_to_i32(120.4, 240.6, 1.6, 19.2),
            Some((120, 241, 2, 19))
        );
        assert_eq!(f64_rect_to_i32(f64::NAN, 10.0, 2.0, 18.0), None);
        assert_eq!(f64_rect_to_i32(10.0, f64::INFINITY, 2.0, 18.0), None);
        assert_eq!(f64_rect_to_i32(2_000_000.0, 10.0, 2.0, 18.0), None);
    }

    #[test]
    fn cursor_fallback_scales_tail_clearance_by_dpi() {
        let r1 = cursor_rect_from_point(500, 400, 1.0);
        assert_eq!(r1.source, CaretAnchorSource::Cursor);
        assert_eq!(r1.x, 500);
        assert_eq!(r1.y, 400);
        assert_eq!(r1.height, 16);

        let r175 = cursor_rect_from_point(-400, 250, 1.75);
        assert_eq!(r175.height, 28);

        let r2 = cursor_rect_from_point(100, 100, 2.0);
        assert_eq!(r2.height, 32);
    }

    #[test]
    fn default_caret_timeout_matches_spec() {
        assert_eq!(DEFAULT_CARET_TIMEOUT, Duration::from_millis(12));
    }

    #[test]
    fn public_types_implement_expected_traits() {
        fn assert_traits<T: std::fmt::Debug + Clone + Copy + PartialEq + Eq + Serialize>() {}
        assert_traits::<CaretAnchorSource>();
        assert_traits::<WindowsAnchorRect>();
    }

    #[cfg(windows)]
    #[test]
    fn live_caret_and_cursor_probes_are_locked_desktop_safe() {
        // Zero-timeout probe skips Tier 1 UIA cleanly and must never stall or panic.
        let _ = get_caret_screen_rect(Duration::ZERO);

        // Must never panic or block indefinitely even on a locked/headless desktop.
        if let Some(caret) = get_caret_screen_rect(DEFAULT_CARET_TIMEOUT) {
            assert!(matches!(
                caret.source,
                CaretAnchorSource::UiAutomation | CaretAnchorSource::Win32Caret
            ));
            assert!(caret.height > 0);
        }

        match get_caret_or_cursor_rect() {
            Ok(anchor) => {
                assert!(anchor.height > 0);
                assert!(anchor.width >= 0);
            }
            // ERROR_ACCESS_DENIED (5) is expected from GetCursorPos when desktop is locked.
            Err(PlatformError::Win32 { code: 5, .. }) => {}
            Err(other) => panic!("unexpected get_caret_or_cursor_rect error: {other}"),
        }
    }
}
