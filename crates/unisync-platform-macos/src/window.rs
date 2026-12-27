use crate::ffi;
use crate::PlatformError;
use std::ffi::c_void;

/// Configures an `NSWindow` / `NSPanel` pointer so summoning or clicking the quick-picker
/// popover never steals keyboard focus from the active target application.
///
/// Applies `.nonactivatingPanel`, floating window level, cross-space collection behavior,
/// and standard `NSPanel` non-activating settings (`isFloatingPanel` + `becomesKeyOnlyIfNeeded`).
///
/// # Safety
/// `ns_window_ptr` must be a valid Objective-C `NSWindow*` (or `NSPanel*`) pointer.
pub unsafe fn make_window_non_activating(ns_window_ptr: *mut c_void) -> Result<(), PlatformError> {
    if ns_window_ptr.is_null() {
        return Err(PlatformError::InvalidArgument(
            "ns_window_ptr must not be null".into(),
        ));
    }
    let status = ffi::unisync_macos_make_window_non_activating(ns_window_ptr);
    if status == 0 {
        Ok(())
    } else {
        Err(PlatformError::Window(format!(
            "failed to configure non-activating panel (status {status})"
        )))
    }
}

/// Configures an `NSWindow` / `NSPanel` as a non-activating floating overlay panel
/// (`NSFloatingWindowLevel` + `NSWindowCollectionBehaviorCanJoinAllSpaces | FullScreenAuxiliary`,
/// plus `NSPanel.isFloatingPanel`, `becomesKeyOnlyIfNeeded`, and `worksWhenModal`) so floating
/// OTP pills and overlays appear above full-screen and active apps without stealing focus.
///
/// # Safety
/// `ns_window_ptr` must be a valid Objective-C `NSWindow*` (or `NSPanel*`) pointer.
pub unsafe fn configure_non_activating_floating_panel(
    ns_window_ptr: *mut c_void,
) -> Result<(), PlatformError> {
    if ns_window_ptr.is_null() {
        return Err(PlatformError::InvalidArgument(
            "ns_window_ptr must not be null".into(),
        ));
    }
    let status = ffi::unisync_macos_configure_non_activating_floating_panel(ns_window_ptr);
    if status == 0 {
        Ok(())
    } else {
        Err(PlatformError::Window(format!(
            "failed to configure non-activating floating panel (status {status})"
        )))
    }
}

/// Upgrades and configures a Tauri `NSWindow` / `TaoWindow` / `NSPanel` for key-only non-activating
/// overlay behavior (`UniSyncKeyOnlyPanel` for `"quick-overlay"` hosting Quick Copied Stack &
/// Quick Shelf).
///
/// Applies `.borderless` + `.nonactivatingPanel` (stripping `.titled`/`.closable`/`.miniaturizable`),
/// `canBecomeKey = true`, `canBecomeMain = false`, `isFloatingPanel = true`,
/// `becomesKeyOnlyIfNeeded = false`, `level = .popUpMenu` (`101 == CGWindowLevelForKey(.popUpMenuWindow)`),
/// `collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .transient, .ignoresCycle, .stationary]`,
/// `hidesOnDeactivate = false`, `isOpaque = false`, and `backgroundColor = .clear`.
///
/// Uses a memory-safe, KVO-aware Objective-C dynamic runtime bridge so `TaoWindow`'s Rust ivars,
/// custom selectors (`sendEvent:`, `setStyleMask:`), `WKWebView` KVO observers, and `dealloc`
/// remain intact.
///
/// # Safety
/// `ns_window_ptr` must be a valid Objective-C `NSWindow*` (or `TaoWindow*` / `NSPanel*`) pointer.
pub unsafe fn configure_key_only_panel(ns_window_ptr: *mut c_void) -> Result<(), PlatformError> {
    if ns_window_ptr.is_null() {
        return Err(PlatformError::InvalidArgument(
            "ns_window_ptr must not be null".into(),
        ));
    }
    let status = ffi::unisync_macos_configure_key_only_panel(ns_window_ptr);
    if status == 0 {
        Ok(())
    } else {
        Err(PlatformError::Window(format!(
            "failed to configure key-only non-activating panel (status {status})"
        )))
    }
}

/// Upgrades and configures a Tauri `NSWindow` / `TaoWindow` / `NSPanel` for strictly passive
/// non-activating HUD behavior (`UniSyncPassiveHudPanel` for `"ambient-hud"` hosting OTP Pill,
/// FIFO Queue Pill, and Team Arrival Blade).
///
/// Same borderless `.nonactivatingPanel` + `.popUpMenu` + cross-Space configuration as
/// [`configure_key_only_panel`], EXCEPT `canBecomeKey = false`, `becomesKeyOnlyIfNeeded = true`,
/// and `worksWhenModal = true` so clicking Paste/Next never steals key-window status.
///
/// # Safety
/// `ns_window_ptr` must be a valid Objective-C `NSWindow*` (or `TaoWindow*` / `NSPanel*`) pointer.
pub unsafe fn configure_passive_hud_panel(ns_window_ptr: *mut c_void) -> Result<(), PlatformError> {
    if ns_window_ptr.is_null() {
        return Err(PlatformError::InvalidArgument(
            "ns_window_ptr must not be null".into(),
        ));
    }
    let status = ffi::unisync_macos_configure_passive_hud_panel(ns_window_ptr);
    if status == 0 {
        Ok(())
    } else {
        Err(PlatformError::Window(format!(
            "failed to configure passive non-activating HUD panel (status {status})"
        )))
    }
}

/// Summons a key-only non-activating panel via `orderFrontRegardless()` + `makeKey()` — NEVER
/// calling `NSApp.activate(ignoringOtherApps:)` so full-screen Spaces never swipe and the user's
/// editor menu bar remains active.
///
/// # Safety
/// `ns_window_ptr` must be a valid Objective-C `NSWindow*` (or `NSPanel*`) pointer.
pub unsafe fn summon_key_only_panel(ns_window_ptr: *mut c_void) -> Result<(), PlatformError> {
    if ns_window_ptr.is_null() {
        return Err(PlatformError::InvalidArgument(
            "ns_window_ptr must not be null".into(),
        ));
    }
    let status = ffi::unisync_macos_summon_key_only_panel(ns_window_ptr);
    if status == 0 {
        Ok(())
    } else {
        Err(PlatformError::Window(format!(
            "failed to summon key-only panel (status {status})"
        )))
    }
}

/// Summons a passive non-activating HUD panel via `orderFrontRegardless()` ONLY — NEVER calling
/// `makeKey()` and NEVER calling `NSApp.activate(ignoringOtherApps:)`.
///
/// # Safety
/// `ns_window_ptr` must be a valid Objective-C `NSWindow*` (or `NSPanel*`) pointer.
pub unsafe fn summon_passive_hud_panel(ns_window_ptr: *mut c_void) -> Result<(), PlatformError> {
    if ns_window_ptr.is_null() {
        return Err(PlatformError::InvalidArgument(
            "ns_window_ptr must not be null".into(),
        ));
    }
    let status = ffi::unisync_macos_summon_passive_hud_panel(ns_window_ptr);
    if status == 0 {
        Ok(())
    } else {
        Err(PlatformError::Window(format!(
            "failed to summon passive HUD panel (status {status})"
        )))
    }
}

/// Dismisses a floating overlay or HUD panel via `orderOut(nil)` so key focus reverts immediately
/// to the active editor underneath before `simulate_paste_cmd_v()`.
///
/// # Safety
/// `ns_window_ptr` must be a valid Objective-C `NSWindow*` (or `NSPanel*`) pointer.
pub unsafe fn dismiss_panel(ns_window_ptr: *mut c_void) -> Result<(), PlatformError> {
    if ns_window_ptr.is_null() {
        return Err(PlatformError::InvalidArgument(
            "ns_window_ptr must not be null".into(),
        ));
    }
    let status = ffi::unisync_macos_dismiss_panel(ns_window_ptr);
    if status == 0 {
        Ok(())
    } else {
        Err(PlatformError::Window(format!(
            "failed to dismiss panel (status {status})"
        )))
    }
}

/// Diagnostic report returned by [`run_panel_self_test`], verifying Objective-C instance sizes,
/// zero direct ivars on `NSPanel` / `UniSync*Panel`, `.popUpMenu` level equivalence, and (when run
/// on the main thread or with an active AppKit runloop) live instantiation, `TaoWindow`-like
/// subclass upgrade, KVO + summon/dismiss non-activating invariants, and leak-free deallocation.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PanelSelfTestReport {
    pub ns_window_instance_size: usize,
    pub ns_panel_instance_size: usize,
    pub key_only_panel_instance_size: usize,
    pub passive_hud_panel_instance_size: usize,
    pub mock_tao_window_instance_size: usize,
    pub ns_panel_direct_ivars: u32,
    pub key_only_panel_direct_ivars: u32,
    pub passive_hud_panel_direct_ivars: u32,
    pub popup_menu_level: i64,
    pub cg_popup_menu_level: i64,
    pub objc_runtime_verified: bool,
    pub live_appkit_verified: bool,
    pub session_key_focus_available: bool,
    pub key_window_acquired: bool,
    pub active_bridge_records_after: usize,
    pub mock_deinit_count: usize,
    pub mock_field_deinit_count: usize,
    pub mock_kvo_removed_count: usize,
    pub error: Option<String>,
}

/// Executes the Swift panel runtime self-test harness.
///
/// Safe to call from any thread (including standard Rust `#[test]` worker threads):
/// - Always verifies Objective-C runtime layout (`class_getInstanceSize`, 0 direct ivars,
///   `.popUpMenu == CGWindowLevelForKey(.popUpMenuWindow)`, dynamic bridge class hierarchy &
///   selector preservation).
/// - When executed on the macOS main thread (e.g. a `harness = false` test target) or while an
///   AppKit runloop is active, also exercises live `UniSyncKeyOnlyPanel`, `UniSyncPassiveHudPanel`,
///   and `UniSyncMockTaoWindow` instantiation, KVO + mode switching, non-activating summon/dismiss,
///   legacy backward-compat upgrades, and leak-free `dealloc`.
pub fn run_panel_self_test() -> Result<PanelSelfTestReport, PlatformError> {
    let (status, buf) = ffi::call_swift_buf(|out_ptr, out_len| unsafe {
        ffi::unisync_macos_panel_self_test(out_ptr, out_len)
    });
    if status < 0 {
        return Err(PlatformError::Window(format!(
            "panel self-test FFI failed (status {status}): {}",
            buf.to_string_lossy()
        )));
    }
    let report: PanelSelfTestReport = serde_json::from_slice(buf.as_slice()).map_err(|err| {
        PlatformError::Serialization(format!("failed to decode PanelSelfTestReport: {err}"))
    })?;
    if status != 0 {
        return Err(PlatformError::Window(format!(
            "panel self-test reported failure (status {status}): {}",
            report.error.as_deref().unwrap_or("unknown error")
        )));
    }
    Ok(report)
}

/// Returns the current global cursor position `(x, y)` in screen points (top-left display
/// origin via CoreGraphics `CGEvent`, falling back to flipped `NSEvent.mouseLocation`).
pub fn get_cursor_screen_pos() -> (f64, f64) {
    let mut x = 0.0f64;
    let mut y = 0.0f64;
    let status = unsafe { ffi::unisync_macos_get_cursor_pos(&mut x, &mut y) };
    if status == 0 {
        (x, y)
    } else {
        (0.0, 0.0)
    }
}

/// Checks whether the current process has macOS Accessibility permission
/// (`AXIsProcessTrustedWithOptions`), optionally prompting the user to grant it.
pub fn is_accessibility_trusted(prompt: bool) -> bool {
    unsafe { ffi::unisync_macos_is_accessibility_trusted(prompt) }
}

/// Records the currently frontmost external `NSRunningApplication` so auto-paste can restore
/// focus to it before posting `Cmd+V`. Returns `true` if a non-self frontmost app was recorded.
pub fn remember_frontmost_app() -> bool {
    unsafe { ffi::unisync_macos_remember_frontmost_app() == 0 }
}

/// Deactivates UniSync (or reactivates the previously remembered `NSRunningApplication`)
/// before synthesizing `Cmd+V`. Returns `true` if focus was handed back.
pub fn deactivate_and_restore_previous_app() -> bool {
    unsafe { ffi::unisync_macos_deactivate_and_activate_previous() == 0 }
}

/// Resolves the hardware virtual keycode for `"v"` under the active macOS keyboard layout
/// (`TISCopyCurrentKeyboardLayoutInputSource` + `UCKeyTranslate`), falling back to `kVK_ANSI_V`.
pub fn resolve_paste_keycode() -> u16 {
    unsafe { ffi::unisync_macos_resolve_paste_keycode() }
}

/// Synthesizes `Cmd+V` into the frontmost application using `CGEventSource(.combinedSessionState)`
/// with ONLY `CGEventFlags.maskCommand` on the dynamically resolved `"v"` virtual keycode,
/// deactivating UniSync / restoring the previous application first if UniSync is frontmost.
pub fn simulate_paste_cmd_v() -> Result<(), PlatformError> {
    let status = unsafe { ffi::unisync_macos_simulate_paste_cmd_v() };
    match status {
        0 => Ok(()),
        1 => Err(PlatformError::AccessibilityNotTrusted),
        2 => Err(PlatformError::InputSynthesis(
            "The paste target did not regain focus. The item is on the clipboard.".into(),
        )),
        other => Err(PlatformError::InputSynthesis(format!(
            "CGEvent Cmd+V synthesis failed (status {other})"
        ))),
    }
}

/// Maximum logical point height accepted for an `AXUIElement` text caret/selection rect.
pub const MAX_VALID_CARET_HEIGHT: f64 = 200.0;

/// Maximum logical point width accepted for an `AXUIElement` text caret/selection rect.
pub const MAX_VALID_CARET_WIDTH: f64 = 16_384.0;

/// Logical point overhang tolerance when checking whether a caret lies inside the focused window.
pub const CARET_WINDOW_BOUNDS_TOLERANCE: f64 = 8.0;

/// Rectangle in logical points (CoreGraphics top-left origin unless explicitly noted as AppKit).
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq)]
pub struct LogicalRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl LogicalRect {
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn is_finite(&self) -> bool {
        self.x.is_finite()
            && self.y.is_finite()
            && self.width.is_finite()
            && self.height.is_finite()
    }

    pub fn max_x(&self) -> f64 {
        self.x + self.width
    }

    pub fn max_y(&self) -> f64 {
        self.y + self.height
    }
}

/// Source of the anchor rect returned by [`get_caret_or_cursor_rect`].
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaretRectSource {
    /// Validated bounding box of the focused text caret/selection from `AXUIElement`.
    TextCaret,
    /// Instant mouse pointer fallback (`CGEvent` / flipped `NSEvent.mouseLocation`).
    MousePointer,
}

/// Anchor rectangle in CoreGraphics top-left logical points with its acquisition source.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq)]
pub struct CaretOrCursorRect {
    pub source: CaretRectSource,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl CaretOrCursorRect {
    pub const fn as_logical_rect(&self) -> LogicalRect {
        LogicalRect {
            x: self.x,
            y: self.y,
            width: self.width,
            height: self.height,
        }
    }
}

/// Metadata about the active external macOS application plus Accessibility trust state.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq, Default)]
pub struct FrontmostAppInfo {
    /// Bundle identifier of the active external app (e.g. `"com.microsoft.VSCode"`).
    /// Never attributes to UniSync itself; `None` if unavailable.
    #[serde(default)]
    pub bundle_id: Option<String>,
    /// Localized display name of the active external app (e.g. `"VS Code"`).
    #[serde(default)]
    pub localized_name: Option<String>,
    /// Whether this process currently has macOS Accessibility trust (`AXIsProcessTrusted()`),
    /// checked without ever prompting the user.
    pub ax_trusted: bool,
}

/// AppKit screen geometry in global logical points (origin at bottom-left of primary display).
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq)]
pub struct AppKitScreenGeometry {
    /// Full `NSScreen.frame` in AppKit global logical coordinates.
    pub frame: LogicalRect,
    /// Usable `NSScreen.visibleFrame` (excluding menu bar & Dock) in AppKit global logical coordinates.
    pub visible_frame: LogicalRect,
}

/// Pure validator for an Accessibility (`AXUIElement`) caret bounding box in CoreGraphics
/// top-left logical points. Mirrors the exact Swift validation in `unisync_macos_get_caret_rect`.
///
/// Rejects:
/// - non-finite coordinates or dimensions (`NaN`, `±inf`)
/// - negative width or absurdly large width (`> MAX_VALID_CARET_WIDTH`)
/// - non-positive or oversized height (`height <= 0.0 || height > 200.0`)
/// - degenerate `(0, 0)` origin (common broken Electron/Chromium/Java AX return)
/// - rects outside `focused_window` (expanded by [`CARET_WINDOW_BOUNDS_TOLERANCE`]), or any
///   `Some(win)` whose own geometry is non-finite or non-positive.
pub fn is_valid_caret_rect(caret: LogicalRect, focused_window: Option<LogicalRect>) -> bool {
    if !caret.is_finite() {
        return false;
    }
    if caret.width < 0.0 || caret.width > MAX_VALID_CARET_WIDTH {
        return false;
    }
    if caret.height <= 0.0 || caret.height > MAX_VALID_CARET_HEIGHT {
        return false;
    }
    if caret.x.abs() < 1e-6 && caret.y.abs() < 1e-6 {
        return false;
    }
    if !caret.max_x().is_finite() || !caret.max_y().is_finite() {
        return false;
    }

    if let Some(win) = focused_window {
        if !win.is_finite() || win.width <= 0.0 || win.height <= 0.0 {
            return false;
        }
        let min_x = win.x - CARET_WINDOW_BOUNDS_TOLERANCE;
        let max_x = win.x + win.width + CARET_WINDOW_BOUNDS_TOLERANCE;
        let min_y = win.y - CARET_WINDOW_BOUNDS_TOLERANCE;
        let max_y = win.y + win.height + CARET_WINDOW_BOUNDS_TOLERANCE;
        if caret.x < min_x || caret.x > max_x || caret.y < min_y || caret.y > max_y {
            return false;
        }
    }

    true
}

/// Returns the focused text caret rectangle via `AXUIElement` (when `AXIsProcessTrusted()` is
/// true and the returned rect passes validation), or falls back immediately (<0.1ms) to the
/// global mouse pointer (`CGEvent` / flipped `NSEvent.mouseLocation`).
///
/// Never prompts for Accessibility permission and never toggles `AXEnhancedUserInterface`.
pub fn get_caret_or_cursor_rect() -> CaretOrCursorRect {
    let mut x = 0.0f64;
    let mut y = 0.0f64;
    let mut width = 0.0f64;
    let mut height = 0.0f64;
    let mut source_raw = 1i32;

    let status = unsafe {
        ffi::unisync_macos_get_caret_rect(
            &mut x,
            &mut y,
            &mut width,
            &mut height,
            &mut source_raw,
        )
    };
    if status != 0 {
        let (cx, cy) = get_cursor_screen_pos();
        return CaretOrCursorRect {
            source: CaretRectSource::MousePointer,
            x: cx,
            y: cy,
            width: 0.0,
            height: 0.0,
        };
    }

    let source = match source_raw {
        0 => CaretRectSource::TextCaret,
        _ => CaretRectSource::MousePointer,
    };
    CaretOrCursorRect {
        source,
        x,
        y,
        width,
        height,
    }
}

/// Returns bundle ID, localized name, and non-prompting Accessibility trust state for the active
/// external macOS application.
///
/// If UniSync itself is frontmost, falls back to the previously remembered external application
/// (ignoring terminated processes) so attribution never points at UniSync itself.
pub fn get_frontmost_app_info() -> Result<FrontmostAppInfo, PlatformError> {
    let (status, buf) = ffi::call_swift_buf(|out_ptr, out_len| unsafe {
        ffi::unisync_macos_get_frontmost_app_info(out_ptr, out_len)
    });
    if status != 0 {
        return Err(PlatformError::Window(format!(
            "failed to query frontmost app info (status {status}): {}",
            buf.to_string_lossy()
        )));
    }
    serde_json::from_slice(buf.as_slice()).map_err(|e| {
        PlatformError::Serialization(format!("frontmost app info json decode failed: {e}"))
    })
}

/// Converts an AppKit bottom-left logical rectangle (`NSScreen.frame` / `visibleFrame`) to
/// CoreGraphics top-left logical coordinates using the primary display's logical height.
///
/// Formula: `cg_y = primary_screen_height - (appkit_rect.y + appkit_rect.height)`.
pub fn appkit_rect_to_cg_logical(
    appkit_rect: LogicalRect,
    primary_screen_height: f64,
) -> LogicalRect {
    LogicalRect {
        x: appkit_rect.x,
        y: primary_screen_height - (appkit_rect.y + appkit_rect.height),
        width: appkit_rect.width,
        height: appkit_rect.height,
    }
}

/// Converts a CoreGraphics top-left logical point `(cg_x, cg_y)` to AppKit global bottom-left
/// logical coordinates using the primary display's logical height.
pub fn cg_point_to_appkit(cg_x: f64, cg_y: f64, primary_screen_height: f64) -> (f64, f64) {
    (cg_x, primary_screen_height - cg_y)
}

fn squared_distance_to_rect(x: f64, y: f64, rect: LogicalRect) -> f64 {
    let min_x = rect.x;
    let max_x = rect.max_x();
    let min_y = rect.y;
    let max_y = rect.max_y();

    let dx = if x < min_x {
        min_x - x
    } else if x > max_x {
        x - max_x
    } else {
        0.0
    };
    let dy = if y < min_y {
        min_y - y
    } else if y > max_y {
        y - max_y
    } else {
        0.0
    };
    dx * dx + dy * dy
}

/// Pure multi-monitor screen resolver matching `unisync_macos_visible_frame_for_point`.
///
/// Given a CoreGraphics top-left logical point `(cg_x, cg_y)` and a slice of AppKit screen
/// geometries (global logical points with origin `(0, 0)` at the bottom-left of the primary
/// display — never `NSScreen.main`), returns the selected screen's `visible_frame` converted to
/// CoreGraphics top-left logical points.
///
/// Selection order:
/// 1. Primary screen height is taken from the screen with `frame.origin == (0, 0)` (fallback `screens[0]`).
/// 2. Half-open containment `[min_x, max_x) x [min_y, max_y)` in CoreGraphics coordinates.
/// 3. Inclusive containment `[min_x, max_x] x [min_y, max_y]` for outer edges.
/// 4. Nearest screen by squared Euclidean distance to `frame` for off-screen points.
pub fn resolve_visible_frame_for_logical_point(
    cg_x: f64,
    cg_y: f64,
    screens: &[AppKitScreenGeometry],
) -> Option<LogicalRect> {
    if !cg_x.is_finite() || !cg_y.is_finite() || screens.is_empty() {
        return None;
    }

    let primary = screens
        .iter()
        .find(|s| s.frame.x.abs() < 1e-6 && s.frame.y.abs() < 1e-6)
        .unwrap_or(&screens[0]);
    let primary_height = primary.frame.height;
    if !primary_height.is_finite() || primary_height <= 0.0 {
        return None;
    }

    let converted: Vec<(LogicalRect, LogicalRect)> = screens
        .iter()
        .filter_map(|s| {
            let cg_frame = appkit_rect_to_cg_logical(s.frame, primary_height);
            let cg_visible = appkit_rect_to_cg_logical(s.visible_frame, primary_height);
            if cg_frame.is_finite()
                && cg_frame.width > 0.0
                && cg_frame.height > 0.0
                && cg_visible.is_finite()
                && cg_visible.width > 0.0
                && cg_visible.height > 0.0
            {
                Some((cg_frame, cg_visible))
            } else {
                None
            }
        })
        .collect();

    if converted.is_empty() {
        return None;
    }

    // Pass 1: half-open [min_x, max_x) x [min_y, max_y)
    for &(cg_frame, cg_visible) in &converted {
        if cg_x >= cg_frame.x
            && cg_x < cg_frame.max_x()
            && cg_y >= cg_frame.y
            && cg_y < cg_frame.max_y()
        {
            return Some(cg_visible);
        }
    }

    // Pass 2: inclusive [min_x, max_x] x [min_y, max_y]
    for &(cg_frame, cg_visible) in &converted {
        if cg_x >= cg_frame.x
            && cg_x <= cg_frame.max_x()
            && cg_y >= cg_frame.y
            && cg_y <= cg_frame.max_y()
        {
            return Some(cg_visible);
        }
    }

    // Pass 3: nearest screen by squared Euclidean distance
    let mut best_visible = converted[0].1;
    let mut best_dist_sq = squared_distance_to_rect(cg_x, cg_y, converted[0].0);
    for &(cg_frame, cg_visible) in &converted[1..] {
        let dist_sq = squared_distance_to_rect(cg_x, cg_y, cg_frame);
        if dist_sq < best_dist_sq {
            best_dist_sq = dist_sq;
            best_visible = cg_visible;
        }
    }
    Some(best_visible)
}

/// Resolves the active `NSScreen` containing CoreGraphics top-left logical point `(x, y)` and
/// returns its `visibleFrame` converted to CoreGraphics top-left logical points.
///
/// Returns `None` if `(x, y)` is non-finite or no display geometry is available.
pub fn visible_frame_for_logical_point(x: f64, y: f64) -> Option<LogicalRect> {
    if !x.is_finite() || !y.is_finite() {
        return None;
    }

    let mut out_x = 0.0f64;
    let mut out_y = 0.0f64;
    let mut out_w = 0.0f64;
    let mut out_h = 0.0f64;
    let status = unsafe {
        ffi::unisync_macos_visible_frame_for_point(
            x,
            y,
            &mut out_x,
            &mut out_y,
            &mut out_w,
            &mut out_h,
        )
    };
    if status == 0
        && out_x.is_finite()
        && out_y.is_finite()
        && out_w.is_finite()
        && out_h.is_finite()
        && out_w > 0.0
        && out_h > 0.0
    {
        Some(LogicalRect::new(out_x, out_y, out_w, out_h))
    } else {
        None
    }
}

/// Clamps `desired` (in CoreGraphics top-left logical points) inside `visible_frame` while
/// preserving an inner `margin` (logical points) around all four edges.
///
/// - Negative or non-finite `margin` is treated as `0.0`.
/// - If `desired` exceeds the inset visible frame on an axis, its size is clamped to fit and
///   anchored at the inset origin on that axis.
/// - If `visible_frame` is invalid (non-finite or non-positive), returns a zero rect.
pub fn clamp_rect_to_visible_frame(
    desired: LogicalRect,
    visible_frame: LogicalRect,
    margin: f64,
) -> LogicalRect {
    if !visible_frame.is_finite() || visible_frame.width <= 0.0 || visible_frame.height <= 0.0 {
        return LogicalRect::new(0.0, 0.0, 0.0, 0.0);
    }

    let clean_margin = if margin.is_finite() && margin > 0.0 {
        margin
    } else {
        0.0
    };
    let mx = clean_margin.min(visible_frame.width * 0.5);
    let my = clean_margin.min(visible_frame.height * 0.5);

    let min_x = visible_frame.x + mx;
    let min_y = visible_frame.y + my;
    let avail_w = (visible_frame.width - 2.0 * mx).max(0.0);
    let avail_h = (visible_frame.height - 2.0 * my).max(0.0);

    let req_w = if desired.width.is_finite() && desired.width > 0.0 {
        desired.width
    } else {
        0.0
    };
    let req_h = if desired.height.is_finite() && desired.height > 0.0 {
        desired.height
    } else {
        0.0
    };

    let width = req_w.min(avail_w);
    let height = req_h.min(avail_h);

    let max_x = min_x + (avail_w - width).max(0.0);
    let max_y = min_y + (avail_h - height).max(0.0);

    let x = if desired.x.is_finite() {
        desired.x.clamp(min_x, max_x)
    } else {
        min_x
    };
    let y = if desired.y.is_finite() {
        desired.y.clamp(min_y, max_y)
    } else {
        min_y
    };

    LogicalRect::new(x, y, width, height)
}

#[cfg(test)]
mod aether_v5_caret_screen_tests {
    use super::*;
    use std::ptr;
    use std::time::Instant;

    #[test]
    fn caret_validation_rejects_degenerate_and_accepts_valid_rects() {
        let win = Some(LogicalRect::new(100.0, 80.0, 900.0, 700.0));

        // Valid I-beam caret (width 0) and selected-word rect inside focused window
        assert!(is_valid_caret_rect(LogicalRect::new(240.0, 320.0, 0.0, 18.0), win));
        assert!(is_valid_caret_rect(LogicalRect::new(240.0, 320.0, 84.0, 200.0), win));
        // Overhang within 8pt window tolerance
        assert!(is_valid_caret_rect(LogicalRect::new(94.0, 74.0, 2.0, 16.0), win));
        assert!(is_valid_caret_rect(LogicalRect::new(1006.0, 786.0, 2.0, 16.0), win));

        // Secondary display with negative CG coordinates inside its negative-origin window
        let upper_left_win = Some(LogicalRect::new(-1200.0, -900.0, 1000.0, 700.0));
        assert!(is_valid_caret_rect(
            LogicalRect::new(-640.0, -420.0, 1.0, 18.0),
            upper_left_win
        ));

        // Degenerate (0, 0) origin — both zero-sized and synthetic-height
        assert!(!is_valid_caret_rect(LogicalRect::new(0.0, 0.0, 0.0, 0.0), None));
        assert!(!is_valid_caret_rect(LogicalRect::new(0.0, 0.0, 1.0, 18.0), None));
        assert!(!is_valid_caret_rect(
            LogicalRect::new(0.0, 0.0, 1.0, 18.0),
            Some(LogicalRect::new(0.0, 0.0, 1440.0, 900.0))
        ));

        // Invalid heights & negative width
        assert!(!is_valid_caret_rect(LogicalRect::new(240.0, 320.0, 2.0, 0.0), win));
        assert!(!is_valid_caret_rect(LogicalRect::new(240.0, 320.0, 2.0, -12.0), win));
        assert!(!is_valid_caret_rect(LogicalRect::new(240.0, 320.0, 2.0, 200.1), win));
        assert!(!is_valid_caret_rect(LogicalRect::new(240.0, 320.0, -1.0, 18.0), win));

        // Non-finite values
        assert!(!is_valid_caret_rect(LogicalRect::new(f64::NAN, 320.0, 2.0, 18.0), win));
        assert!(!is_valid_caret_rect(LogicalRect::new(240.0, f64::INFINITY, 2.0, 18.0), win));
        assert!(!is_valid_caret_rect(LogicalRect::new(240.0, 320.0, f64::NEG_INFINITY, 18.0), win));
        assert!(!is_valid_caret_rect(LogicalRect::new(240.0, 320.0, 2.0, f64::NAN), win));

        // Completely outside focused window
        assert!(!is_valid_caret_rect(LogicalRect::new(50.0, 320.0, 2.0, 18.0), win));
        assert!(!is_valid_caret_rect(LogicalRect::new(1050.0, 320.0, 2.0, 18.0), win));
        assert!(!is_valid_caret_rect(LogicalRect::new(240.0, 20.0, 2.0, 18.0), win));
        assert!(!is_valid_caret_rect(LogicalRect::new(240.0, 820.0, 2.0, 18.0), win));

        // Invalid focused window bounds
        assert!(!is_valid_caret_rect(
            LogicalRect::new(240.0, 320.0, 2.0, 18.0),
            Some(LogicalRect::new(100.0, 80.0, 0.0, 700.0))
        ));
    }

    #[test]
    fn multi_monitor_retina_2x_plus_1x_coordinate_conversion_and_selection() {
        // Primary: Retina 2x MacBook Pro (1512x982 logical pts, 37pt notch top, 70pt Dock bottom)
        // Right:   External 1x 1080p (1920x1080) aligned at top (AppKit y = 982 - 1080 = -98), 25pt menu bar
        // Above:   External 1x 1440p (2560x1440) stacked above primary (AppKit y = 982), centered at x = -524, 25pt menu bar
        // Left:    External 1x 1080p (1920x1080) to the left, bottom-aligned (AppKit y = 0), 60pt left Dock, 25pt menu bar
        // Deliberately place primary NOT at index 0 to prove primary height uses origin==(0,0), not index 0 or NSScreen.main!
        let screens = vec![
            AppKitScreenGeometry {
                frame: LogicalRect::new(1512.0, -98.0, 1920.0, 1080.0),
                visible_frame: LogicalRect::new(1512.0, -98.0, 1920.0, 1055.0),
            },
            AppKitScreenGeometry {
                frame: LogicalRect::new(0.0, 0.0, 1512.0, 982.0),
                visible_frame: LogicalRect::new(0.0, 70.0, 1512.0, 875.0),
            },
            AppKitScreenGeometry {
                frame: LogicalRect::new(-524.0, 982.0, 2560.0, 1440.0),
                visible_frame: LogicalRect::new(-524.0, 982.0, 2560.0, 1415.0),
            },
            AppKitScreenGeometry {
                frame: LogicalRect::new(-1920.0, 0.0, 1920.0, 1080.0),
                visible_frame: LogicalRect::new(-1860.0, 0.0, 1860.0, 1055.0),
            },
        ];

        // Primary display interior & (0, 0) seam belong to primary (CG visible: y=37, h=875 -> bottom=912)
        let primary_vis = LogicalRect::new(0.0, 37.0, 1512.0, 875.0);
        assert_eq!(resolve_visible_frame_for_logical_point(400.0, 500.0, &screens), Some(primary_vis));
        assert_eq!(resolve_visible_frame_for_logical_point(0.0, 0.0, &screens), Some(primary_vis));

        // Right 1x monitor interior & seam x=1512 & outer maxX=3432, maxY=1080
        let right_vis = LogicalRect::new(1512.0, 25.0, 1920.0, 1055.0);
        assert_eq!(resolve_visible_frame_for_logical_point(1512.0, 100.0, &screens), Some(right_vis));
        assert_eq!(resolve_visible_frame_for_logical_point(2000.0, 1000.0, &screens), Some(right_vis));
        assert_eq!(resolve_visible_frame_for_logical_point(3432.0, 1080.0, &screens), Some(right_vis));

        // Upper monitor (negative CG Y: [-1440, 0), visible: y=-1415, h=1415)
        let upper_vis = LogicalRect::new(-524.0, -1415.0, 2560.0, 1415.0);
        assert_eq!(resolve_visible_frame_for_logical_point(200.0, -1.0, &screens), Some(upper_vis));
        assert_eq!(resolve_visible_frame_for_logical_point(200.0, -700.0, &screens), Some(upper_vis));

        // Left monitor (negative CG X: [-1920, 0), CG Y: [-98, 982), visible: x=-1860, y=-73, w=1860, h=1055)
        let left_vis = LogicalRect::new(-1860.0, -73.0, 1860.0, 1055.0);
        assert_eq!(resolve_visible_frame_for_logical_point(-1.0, 500.0, &screens), Some(left_vis));
        assert_eq!(resolve_visible_frame_for_logical_point(-1920.0, 982.0, &screens), Some(left_vis));

        // Off-screen point far to the right falls back to nearest screen (right monitor)
        assert_eq!(resolve_visible_frame_for_logical_point(5000.0, 400.0, &screens), Some(right_vis));
        // Off-screen point far above falls back to upper monitor
        assert_eq!(resolve_visible_frame_for_logical_point(200.0, -2500.0, &screens), Some(upper_vis));

        // Non-finite or empty screens return None
        assert_eq!(resolve_visible_frame_for_logical_point(f64::NAN, 0.0, &screens), None);
        assert_eq!(resolve_visible_frame_for_logical_point(0.0, 0.0, &[]), None);

        // Point roundtrip helper
        assert_eq!(cg_point_to_appkit(2000.0, 1000.0, 982.0), (2000.0, -18.0));
    }

    #[test]
    fn clamp_rect_respects_margins_negative_monitors_and_oversized_panels() {
        let primary_vis = LogicalRect::new(0.0, 37.0, 1512.0, 875.0);
        let clamped = clamp_rect_to_visible_frame(
            LogicalRect::new(1400.0, 800.0, 360.0, 420.0),
            primary_vis,
            12.0,
        );
        assert_eq!(clamped, LogicalRect::new(1140.0, 480.0, 360.0, 420.0));

        // Upper monitor with negative coordinates
        let upper_vis = LogicalRect::new(-524.0, -1415.0, 2560.0, 1415.0);
        let clamped_upper = clamp_rect_to_visible_frame(
            LogicalRect::new(-600.0, -1500.0, 400.0, 300.0),
            upper_vis,
            8.0,
        );
        assert_eq!(clamped_upper, LogicalRect::new(-516.0, -1407.0, 400.0, 300.0));

        // Oversized panel shrinks cleanly into inset frame
        let oversized = clamp_rect_to_visible_frame(
            LogicalRect::new(50.0, 50.0, 3000.0, 2000.0),
            primary_vis,
            10.0,
        );
        assert_eq!(oversized, LogicalRect::new(10.0, 47.0, 1492.0, 855.0));
    }

    #[test]
    fn ffi_null_guards_and_live_calls_execute_cleanly() {
        unsafe {
            assert_eq!(
                ffi::unisync_macos_get_caret_rect(
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                ),
                -1
            );
            assert_eq!(
                ffi::unisync_macos_get_frontmost_app_info(ptr::null_mut(), ptr::null_mut()),
                -1
            );
            assert_eq!(
                ffi::unisync_macos_visible_frame_for_point(
                    0.0,
                    0.0,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                ),
                -1
            );
        }

        assert_eq!(visible_frame_for_logical_point(f64::NAN, 0.0), None);
        assert_eq!(visible_frame_for_logical_point(0.0, f64::INFINITY), None);

        let caret = get_caret_or_cursor_rect();
        assert!(caret.as_logical_rect().is_finite());

        let app_info = get_frontmost_app_info().expect("frontmost app info should succeed");
        assert_eq!(app_info.ax_trusted, is_accessibility_trusted(false));
        assert_ne!(app_info.bundle_id.as_deref(), Some(""));
        assert_ne!(app_info.localized_name.as_deref(), Some(""));

        let vis = visible_frame_for_logical_point(caret.x, caret.y);
        if let Some(frame) = vis {
            assert!(frame.is_finite());
            assert!(frame.width > 0.0 && frame.height > 0.0);
        }

        // Stress loop to verify zero crashes, zero deadlocks, and clean buffer deallocation
        let start = Instant::now();
        for _ in 0..100 {
            let c = get_caret_or_cursor_rect();
            assert!(c.as_logical_rect().is_finite());
            let info = get_frontmost_app_info().expect("frontmost app info stress");
            assert_eq!(info.ax_trusted, app_info.ax_trusted);
            let _ = visible_frame_for_logical_point(c.x, c.y);
        }
        let elapsed = start.elapsed();
        assert!(
            elapsed.as_secs() < 5,
            "100 FFI iterations should complete rapidly, took {elapsed:?}"
        );
    }
}
