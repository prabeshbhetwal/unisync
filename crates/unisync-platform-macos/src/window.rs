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
