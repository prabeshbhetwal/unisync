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
        other => Err(PlatformError::InputSynthesis(format!(
            "CGEvent Cmd+V synthesis failed (status {other})"
        ))),
    }
}
