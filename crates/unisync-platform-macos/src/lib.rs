//! Native macOS platform bridge for UniSync.
//!
//! Wraps a statically linked Swift library (`libunisync_macos_swift.a`) providing:
//! 1. `NSPasteboard` monitor (200 ms polling + before/after `changeCount` torn-read guard,
//!    multi-representation capture, privacy/Universal Clipboard attribution, and incoming
//!    remote sync writes tagged with `com.unisync.origin`).
//! 2. Lazy remote file provisioning via `NSPasteboardItemDataProvider` (zero bytes pulled
//!    until `Cmd+V`, then verified BLAKE3 staging in `~/Library/Caches/UniSync/staging/`).
//! 3. Non-activating floating window setup (`.nonactivatingPanel` + `NSPanel`),
//!    cursor screen positioning, Accessibility trust check, layout-aware `CGEventFlags`-only `Cmd+V`.
//! 4. Apple Keychain vault (`KeychainSecretVault`) implementing `unisync_core::SecretVault`.
//! 5. Native Apple Vision OCR (`VNRecognizeTextRequest`).
//! 6. `LaunchAgent` login autostart (`~/Library/LaunchAgents/com.unisync.desktop.plist`).

pub mod activity;
pub mod clipboard_logic;

pub use activity::{
    normalize_activity_reason, ActivityHandleTable, BackgroundActivityGuard,
    DEFAULT_BACKGROUND_ACTIVITY_REASON, INVALID_ACTIVITY_HANDLE,
};
pub use clipboard_logic::{
    evaluate_remote_clipboard_policy, is_attachment_record, normalize_otp_pasteboard_code,
    otp_pasteboard_matches, record_attachment_bytes, AvailabilityOutcome, PendingImageRetryState,
    RemotePastePolicyDecision, AUTO_GENERATED_PASTEBOARD_TYPE, TRANSIENT_PASTEBOARD_TYPE,
    UNISYNC_ORIGIN_PASTEBOARD_TYPE,
};
pub use unisync_protocol::{ClipboardDownloadMode, ClipboardDownloadPolicy};

#[cfg(target_os = "macos")]
pub mod autostart;
#[cfg(target_os = "macos")]
pub mod clipboard;
#[cfg(target_os = "macos")]
mod ffi;
#[cfg(target_os = "macos")]
pub mod keychain;
#[cfg(target_os = "macos")]
pub mod messages_otp;
#[cfg(target_os = "macos")]
pub mod ocr;
#[cfg(target_os = "macos")]
pub mod updater;
#[cfg(target_os = "macos")]
pub mod window;

#[cfg(target_os = "macos")]
use thiserror::Error;

#[cfg(target_os = "macos")]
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

#[cfg(target_os = "macos")]
pub use activity::{
    active_background_activity_count, begin_background_activity, end_background_activity,
};
#[cfg(target_os = "macos")]
pub use autostart::{
    is_autostart_enabled, launch_agent_plist_path, set_autostart, set_autostart_in_dir,
    LAUNCH_AGENT_LABEL,
};
#[cfg(target_os = "macos")]
pub use clipboard::{
    clean_staging_item, clear_otp_item_if_matches, clear_pasteboard_if_matches,
    current_change_count, default_staging_root, fulfill_lazy_file_token, probe_pasteboard,
    read_pasteboard_snapshot, register_lazy_remote_files, write_image_with_origin,
    write_otp_item_to_pasteboard, write_otp_to_pasteboard, write_record_plain_text_to_pasteboard,
    write_record_to_pasteboard, write_record_to_pasteboard_with_staging, write_text_with_origin,
    write_text_with_origin_and_url, CapturedImage, LazyFileRegistration, MacosClipboardService,
    PasteboardBackupGuard, PasteboardProbeResult, PasteboardSnapshot,
};
#[cfg(target_os = "macos")]
pub use keychain::KeychainSecretVault;
#[cfg(target_os = "macos")]
pub use messages_otp::{
    apple_message_date_to_unix_ms, check_messages_access, check_messages_access_at,
    default_messages_db_path, extract_text_from_attributed_body, MessagesAccessStatus,
    MessagesOtpPoller, MessagesOtpWatcher,
};
#[cfg(target_os = "macos")]
pub use ocr::{recognize_text_from_image_bytes, recognize_text_thoroughly, render_text_png};
#[cfg(target_os = "macos")]
pub use updater::{
    check_native_sparkle_updates, is_native_sparkle_available, start_native_sparkle,
};
#[cfg(target_os = "macos")]
pub use window::{
    configure_key_only_panel, configure_non_activating_floating_panel, configure_passive_hud_panel,
    deactivate_and_restore_previous_app, dismiss_panel, get_cursor_screen_pos,
    is_accessibility_trusted, make_window_non_activating, remember_frontmost_app,
    resolve_paste_keycode, run_panel_self_test, simulate_paste_cmd_v, summon_key_only_panel,
    summon_passive_hud_panel, PanelSelfTestReport,
};
#[cfg(target_os = "macos")]
pub use window::{
    appkit_rect_to_cg_logical, cg_point_to_appkit, clamp_rect_to_visible_frame,
    get_caret_or_cursor_rect, get_frontmost_app_info, is_valid_caret_rect,
    resolve_visible_frame_for_logical_point, visible_frame_for_logical_point,
    AppKitScreenGeometry, CaretOrCursorRect, CaretRectSource, FrontmostAppInfo, LogicalRect,
    CARET_WINDOW_BOUNDS_TOLERANCE, MAX_VALID_CARET_HEIGHT, MAX_VALID_CARET_WIDTH,
};
