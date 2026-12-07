//! Native macOS Sparkle 2 (`Sparkle.framework` / `SPUStandardUpdaterController`) wrapper.
//!
//! When running inside a packaged `UniSync.app` bundle embedding `Contents/Frameworks/Sparkle.framework`
//! with `SUFeedURL` and `SUPublicEDKey` in `Info.plist`, this activates genuine Sparkle 2 native UI
//! and automatic `.app` bundle replacement. Outside a `.app` bundle (e.g. `cargo run`), callers fall
//! back seamlessly to `unisync_core::updater`'s Sparkle Appcast 2.0 Ed25519 engine.

use crate::ffi;

/// Returns `true` when `Sparkle.framework` is bundled and `SPUStandardUpdaterController` is available.
pub fn is_native_sparkle_available() -> bool {
    unsafe { ffi::unisync_macos_sparkle_is_available() }
}

/// Starts the embedded Sparkle 2 `SPUStandardUpdaterController` background scheduler if bundled.
pub fn start_native_sparkle() -> bool {
    unsafe { ffi::unisync_macos_sparkle_start() == 0 }
}

/// Triggers Sparkle 2's interactive `checkForUpdates:` UI dialog if bundled.
pub fn check_native_sparkle_updates() -> bool {
    unsafe { ffi::unisync_macos_sparkle_check_updates() == 0 }
}
