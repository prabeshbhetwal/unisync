//! Native macOS platform bridge for UniSync.
//!
//! Wraps a statically linked Swift library (`libunisync_macos_swift.a`) providing:
//! 1. `NSPasteboard` monitor (200 ms polling + before/after `changeCount` torn-read guard,
//!    multi-representation capture, privacy/Universal Clipboard attribution, and incoming
//!    remote sync writes tagged with `com.unisync.origin`).
//! 2. Lazy remote file provisioning via `NSPasteboardItemDataProvider` (zero bytes pulled
//!    until `Cmd+V`, then verified BLAKE3 staging in `~/Library/Caches/UniSync/staging/`).
//! 3. Non-activating floating window setup (`.nonactivatingPanel` + `_setPreventsActivation:`),
//!    cursor screen positioning, Accessibility trust check, and `CGEventFlags`-only `Cmd+V`.
//! 4. Apple Keychain vault (`KeychainSecretVault`) implementing `unisync_core::SecretVault`.
//! 5. Native Apple Vision OCR (`VNRecognizeTextRequest`).
//! 6. `LaunchAgent` login autostart (`~/Library/LaunchAgents/com.unisync.desktop.plist`).

#![cfg(target_os = "macos")]

pub mod autostart;
pub mod clipboard;
mod ffi;
pub mod keychain;
pub mod ocr;
pub mod updater;
pub mod window;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum PlatformError {
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
    #[error("macOS pasteboard operation failed: {0}")]
    Pasteboard(String),
    #[error("accessibility permission is not granted for this process")]
    AccessibilityNotTrusted,
    #[error("CGEvent synthesis failed: {0}")]
    InputSynthesis(String),
    #[error("Apple Vision OCR failed: {0}")]
    Ocr(String),
    #[error("macOS Keychain operation failed (OSStatus {status}): {message}")]
    Keychain { status: i32, message: String },
    #[error("window configuration failed: {0}")]
    Window(String),
    #[error("LaunchAgent autostart failed: {0}")]
    Autostart(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("engine error: {0}")]
    Engine(#[from] unisync_core::EngineError),
    #[error("serialization error: {0}")]
    Serialization(String),
}

pub use autostart::{
    is_autostart_enabled, launch_agent_plist_path, set_autostart, set_autostart_in_dir,
    LAUNCH_AGENT_LABEL,
};
pub use clipboard::{
    clean_staging_item, current_change_count, default_staging_root, fulfill_lazy_file_token,
    probe_pasteboard, read_pasteboard_snapshot, register_lazy_remote_files,
    write_image_with_origin, write_record_to_pasteboard, write_record_to_pasteboard_with_staging,
    write_text_with_origin, CapturedImage, LazyFileRegistration, MacosClipboardService,
    PasteboardBackupGuard, PasteboardProbeResult, PasteboardSnapshot,
};
pub use keychain::KeychainSecretVault;
pub use ocr::{recognize_text_from_image_bytes, render_text_png};
pub use updater::{
    check_native_sparkle_updates, is_native_sparkle_available, start_native_sparkle,
};
pub use window::{
    get_cursor_screen_pos, is_accessibility_trusted, make_window_non_activating,
    simulate_paste_cmd_v,
};
