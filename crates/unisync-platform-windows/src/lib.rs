//! Native Windows platform engine for UniSync.
//!
//! Provides:
//! - Pure event-driven clipboard monitoring (`AddClipboardFormatListener` / `WM_CLIPBOARDUPDATE`)
//! - Multi-representation capture & write (`CF_UNICODETEXT`, `HTML Format`, `Rich Text Format`, `PNG`/`CF_DIB`, `CF_HDROP`)
//! - Delayed `CF_HDROP` rendering (`WM_RENDERFORMAT`) for lazy on-demand remote file download on Ctrl+V
//! - Privacy & loop guards (`UniSyncOrigin`, `ExcludeClipboardContentFromMonitorProcessing`, `CanIncludeInClipboardHistory`)
//! - Non-activating floating window helper (`WS_EX_NOACTIVATE`), instant DWM overlay
//!   configuration (`DWMWA_TRANSITIONS_FORCEDISABLED`), foreground app metadata, 3-tier
//!   STA UIA / Win32 caret & cursor positioning, and `SendInput` `Ctrl+V` auto-paste
//! - Built-in Windows WinRT OCR (`Windows.Media.Ocr`), EcoQoS / `ProcessPowerThrottling` opt-out, & `HKCU\Run` autostart

pub mod caret;
pub mod cf_html;
pub mod media;
pub mod notifications;
pub mod power;
pub mod remote_policy;
pub mod retry;
#[cfg(windows)]
pub mod clipboard;
#[cfg(windows)]
pub mod input;
#[cfg(windows)]
pub mod system;

pub use caret::{
    get_caret_or_cursor_rect, get_caret_screen_rect, is_valid_caret_rect, CaretAnchorSource,
    WindowsAnchorRect, DEFAULT_CARET_TIMEOUT,
};
pub use notifications::{
    filetime_100ns_to_unix_ms, is_self_notification_app, map_notification_to_otp_input,
    notification_access_status, request_notification_access, NotificationAccessStatus,
    NotificationStatusReport, RawWindowsNotification, WindowsNotificationWatcher,
};
pub use power::{
    disable_process_power_throttling, restore_default_process_power_throttling,
    PowerThrottlingReport, PowerThrottlingStatus, ProcessPowerThrottlingGuard,
    POWER_THROTTLING_CURRENT_VERSION, POWER_THROTTLING_EXECUTION_SPEED,
    POWER_THROTTLING_OPT_OUT_STATE_MASK,
};
pub use remote_policy::{
    evaluate_engine_remote_clipboard_policy, evaluate_remote_clipboard_policy,
    is_attachment_record, record_attachment_bytes, ClipboardDownloadMode, ClipboardDownloadPolicy,
    RemotePastePolicyDecision, WindowsRemoteRevisionState,
};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum PlatformError {
    #[error("Win32 API call `{api}` failed (code={code})")]
    Win32 { api: &'static str, code: u32 },
    #[error("clipboard open timed out due to contention")]
    ClipboardContention,
    #[error("OCR failed: {0}")]
    Ocr(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("engine error: {0}")]
    Engine(#[from] unisync_core::EngineError),
    #[error("platform error: {0}")]
    Other(String),
}

#[cfg(windows)]
pub use clipboard::{
    clear_clipboard_if_matches, clear_otp_item_if_matches, clipboard_text_matches_otp,
    normalize_hdrop_paths, write_otp_item_to_clipboard, write_otp_to_clipboard,
    ClipboardWriteRequest, WindowsClipboardService, EPHEMERAL_OTP_PRIVACY_FORMATS,
};
#[cfg(windows)]
pub use input::{
    configure_instant_overlay_window, disable_dwm_transitions_and_round, get_app_info_for_hwnd,
    get_cursor_screen_pos, get_foreground_app_info, get_foreground_hwnd,
    is_foreground_window_elevated, make_hwnd_non_activating, normalize_process_display_name,
    restore_foreground_hwnd, simulate_paste_ctrl_v, ForegroundAppInfo,
};
#[cfg(windows)]
pub use system::{recognize_text_from_image_bytes, set_autostart};
