use crate::ffi;
use crate::PlatformError;
use std::ffi::c_void;

/// Configures an `NSWindow` / `NSPanel` pointer so summoning or clicking the quick-picker
/// popover never steals keyboard focus from the active target application.
///
/// Applies `.nonactivatingPanel`, floating window level, cross-space collection behavior,
/// and safely invokes `_setPreventsActivation:` if supported by AppKit.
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

/// Returns the current global cursor position `(x, y)` in screen points (top-left display
/// origin via CoreGraphics `CGEvent`, falling back to `NSEvent.mouseLocation`).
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

/// Synthesizes `Cmd+V` into the frontmost application using `CGEventSource(.combinedSessionState)`
/// with ONLY `CGEventFlags.maskCommand` on virtual keycode `9` (`V`), never injecting synthetic
/// Command modifier key down/up events.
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
