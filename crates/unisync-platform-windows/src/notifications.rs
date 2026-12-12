//! Windows WinRT `UserNotificationListener` outbound OTP capture bridge.
//!
//! Privacy & safety invariants:
//! - Notification bodies are inspected strictly in memory via callback (`OtpCaptureInput`)
//!   and NEVER written to disk or transmitted by this module.
//! - Gracefully handles unpackaged Win32 runs, older Windows versions, headless sessions,
//!   and denied notification permissions without ever panicking or crashing the host app.

use serde::{Deserialize, Serialize};
#[cfg(any(windows, test))]
use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
#[cfg(windows)]
use std::time::Duration;
use std::time::{SystemTime, UNIX_EPOCH};
#[cfg(windows)]
use tracing::{debug, info, warn};
use unisync_core::OtpCaptureInput;
use unisync_protocol::OtpChannel;

#[cfg(windows)]
use windows::Foundation::TypedEventHandler;
#[cfg(windows)]
use windows::UI::Notifications::Management::{
    UserNotificationListener, UserNotificationListenerAccessStatus,
};
#[cfg(windows)]
use windows::UI::Notifications::{
    KnownNotificationBindings, NotificationKinds, UserNotification, UserNotificationChangedEventArgs,
    UserNotificationChangedKind,
};
#[cfg(windows)]
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};

/// Unix epoch (1970-01-01T00:00:00Z) in Windows FILETIME 100-nanosecond ticks since 1601-01-01.
const WINDOWS_EPOCH_OFFSET_100NS: i64 = 116_444_736_000_000_000;
const TICKS_PER_MS: i64 = 10_000;
#[cfg(any(windows, test))]
const MAX_SEEN_NOTIFICATION_IDS: usize = 512;
#[cfg(windows)]
const FALLBACK_POLL_INTERVAL: Duration = Duration::from_millis(1500);

/// Access state of Windows `UserNotificationListener`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationAccessStatus {
    Allowed,
    Denied,
    Unspecified,
    Unavailable,
}

impl NotificationAccessStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allowed => "allowed",
            Self::Denied => "denied",
            Self::Unspecified => "unspecified",
            Self::Unavailable => "unavailable",
        }
    }
}

/// Diagnostic report describing Windows toast notification listener availability & access.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationStatusReport {
    pub access: NotificationAccessStatus,
    pub detail: String,
}

/// Minimal in-memory projection of a Windows toast notification prior to `OtpCaptureInput` mapping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawWindowsNotification {
    pub notification_id: u32,
    pub app_id: Option<String>,
    pub app_name: Option<String>,
    pub text_lines: Vec<String>,
    pub created_at_ms: u64,
}

/// Converts a WinRT `Windows::Foundation::DateTime::UniversalTime` (100ns ticks since 1601-01-01)
/// into Unix epoch milliseconds.
pub fn filetime_100ns_to_unix_ms(universal_time: i64) -> u64 {
    if universal_time <= WINDOWS_EPOCH_OFFSET_100NS {
        return 0;
    }
    ((universal_time - WINDOWS_EPOCH_OFFSET_100NS) / TICKS_PER_MS) as u64
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Returns `true` if a notification originated from UniSync itself (preventing self-capture loops).
pub fn is_self_notification_app(app_id: Option<&str>, app_name: Option<&str>) -> bool {
    let matches_self = |raw: &str| {
        let lower = raw.trim().to_ascii_lowercase();
        lower == "unisync"
            || lower.starts_with("org.unisync")
            || lower.contains("unisync.desktop")
            || lower.contains("unisync_desktop")
    };
    app_id.is_some_and(matches_self) || app_name.is_some_and(matches_self)
}

/// Maps a raw Windows toast notification into a local-only [`OtpCaptureInput`] for
/// `unisync_core::extract_otp` / `UniSyncEngine::capture_otp`.
///
/// Returns `None` for empty notifications or UniSync's own toasts.
pub fn map_notification_to_otp_input(notif: &RawWindowsNotification) -> Option<OtpCaptureInput> {
    let app_id = notif
        .app_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let app_name = notif
        .app_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    if is_self_notification_app(app_id.as_deref(), app_name.as_deref()) {
        return None;
    }

    let cleaned_lines: Vec<String> = notif
        .text_lines
        .iter()
        .map(|line| line.trim())
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect();
    if cleaned_lines.is_empty() {
        return None;
    }

    let title = if cleaned_lines.len() >= 2 {
        Some(cleaned_lines[0].clone())
    } else {
        None
    };

    // Toast headers from Phone Link, Outlook, Teams, Slack, and browser web-push notifications
    // typically place the sender or service label on line 0.
    let sender = title
        .as_deref()
        .filter(|first| first.chars().count() <= 80 && !first.contains('\n'))
        .filter(|first| {
            app_name
                .as_deref()
                .is_none_or(|app| !app.eq_ignore_ascii_case(first))
        })
        .map(str::to_string)
        .or_else(|| app_name.clone());

    let raw_text = cleaned_lines.join("\n");
    let received_at_ms = if notif.created_at_ms > 0 {
        notif.created_at_ms
    } else {
        now_unix_ms()
    };

    Some(OtpCaptureInput {
        raw_text,
        title,
        sender,
        app_id,
        app_name,
        channel: OtpChannel::Notification,
        received_at_ms,
    })
}

/// Bounded FIFO deduplication ring for WinRT notification IDs.
#[cfg(any(windows, test))]
#[derive(Debug, Default)]
struct SeenNotificationIds {
    set: HashSet<u32>,
    order: VecDeque<u32>,
}

#[cfg(any(windows, test))]
impl SeenNotificationIds {
    fn insert(&mut self, id: u32) -> bool {
        if !self.set.insert(id) {
            return false;
        }
        self.order.push_back(id);
        while self.order.len() > MAX_SEEN_NOTIFICATION_IDS {
            if let Some(evicted) = self.order.pop_front() {
                self.set.remove(&evicted);
            }
        }
        true
    }
}

#[cfg(windows)]
struct WinRtGuard {
    should_uninit: bool,
}

#[cfg(windows)]
impl WinRtGuard {
    fn init_mta() -> Self {
        let hr = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
        // S_OK (0) or S_FALSE (1) means we own a balanced RoUninitialize.
        // RPC_E_CHANGED_MODE means WinRT/COM is already initialized as STA on this thread.
        Self {
            should_uninit: hr.is_ok(),
        }
    }
}

#[cfg(windows)]
impl Drop for WinRtGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe {
                RoUninitialize();
            }
        }
    }
}

#[cfg(windows)]
fn map_winrt_access(status: UserNotificationListenerAccessStatus) -> NotificationStatusReport {
    match status {
        UserNotificationListenerAccessStatus::Allowed => NotificationStatusReport {
            access: NotificationAccessStatus::Allowed,
            detail: "Windows notification access is enabled for local OTP detection.".into(),
        },
        UserNotificationListenerAccessStatus::Denied => NotificationStatusReport {
            access: NotificationAccessStatus::Denied,
            detail: "Notification access is denied. Enable access in Windows Settings → Privacy & security → Notifications.".into(),
        },
        _ => NotificationStatusReport {
            access: NotificationAccessStatus::Unspecified,
            detail: "Windows notification access has not been granted yet. Click Request Access to enable automatic OTP capture from SMS, Phone Link, and Email toasts.".into(),
        },
    }
}

#[cfg(windows)]
fn format_winrt_unavailable(err: &windows::core::Error) -> NotificationStatusReport {
    let code = err.code().0 as u32;
    let detail = match code {
        // APPMODEL_ERROR_NO_PACKAGE (0x80073D54) or E_ACCESSDENIED (0x80070005)
        0x8007_3D54 | 0x8007_0005 => {
            "Windows Notification Listener requires packaged app identity or granted Notification Access. Clipboard OTP sync, Browser Extension autofill, and IMAP Email bridge remain fully active.".into()
        }
        _ => format!(
            "Windows Notification Listener is unavailable in this session ({err}). Clipboard OTP sync and IMAP Email bridge remain active."
        ),
    };
    NotificationStatusReport {
        access: NotificationAccessStatus::Unavailable,
        detail,
    }
}

/// Checks current WinRT `UserNotificationListener` access status safely without prompting.
pub fn notification_access_status() -> NotificationStatusReport {
    #[cfg(windows)]
    {
        let _guard = WinRtGuard::init_mta();
        let listener = match UserNotificationListener::Current() {
            Ok(l) => l,
            Err(err) => return format_winrt_unavailable(&err),
        };
        match listener.GetAccessStatus() {
            Ok(status) => map_winrt_access(status),
            Err(err) => format_winrt_unavailable(&err),
        }
    }
    #[cfg(not(windows))]
    {
        NotificationStatusReport {
            access: NotificationAccessStatus::Unavailable,
            detail: "Windows notification listener is only available on Windows.".into(),
        }
    }
}

/// Requests Windows notification listener access from the OS (safe in unpackaged/headless contexts).
pub fn request_notification_access() -> NotificationStatusReport {
    #[cfg(windows)]
    {
        let _guard = WinRtGuard::init_mta();
        let listener = match UserNotificationListener::Current() {
            Ok(l) => l,
            Err(err) => return format_winrt_unavailable(&err),
        };
        match listener.RequestAccessAsync().and_then(|op| op.join()) {
            Ok(status) => map_winrt_access(status),
            Err(err) => format_winrt_unavailable(&err),
        }
    }
    #[cfg(not(windows))]
    {
        NotificationStatusReport {
            access: NotificationAccessStatus::Unavailable,
            detail: "Windows notification listener is only available on Windows.".into(),
        }
    }
}

#[cfg(windows)]
fn extract_raw_notification(notif: &UserNotification) -> Option<RawWindowsNotification> {
    let notification_id = notif.Id().ok()?;
    let created_at_ms = notif
        .CreationTime()
        .map(|dt| filetime_100ns_to_unix_ms(dt.UniversalTime))
        .unwrap_or_else(|_| now_unix_ms());

    let (app_id, app_name) = match notif.AppInfo() {
        Ok(info) => {
            let id = info.AppUserModelId().ok().map(|s| s.to_string_lossy());
            let name = info
                .DisplayInfo()
                .ok()
                .and_then(|d| d.DisplayName().ok())
                .map(|s| s.to_string_lossy());
            (id, name)
        }
        Err(_) => (None, None),
    };

    let mut text_lines = Vec::new();
    if let Ok(inner) = notif.Notification() {
        if let Ok(visual) = inner.Visual() {
            let toast_binding = KnownNotificationBindings::ToastGeneric()
                .ok()
                .and_then(|template| visual.GetBinding(&template).ok());
            if let Some(binding) = toast_binding {
                if let Ok(elements) = binding.GetTextElements() {
                    if let Ok(count) = elements.Size() {
                        for idx in 0..count {
                            if let Ok(el) = elements.GetAt(idx) {
                                if let Ok(text) = el.Text() {
                                    let s = text.to_string_lossy();
                                    if !s.trim().is_empty() {
                                        text_lines.push(s);
                                    }
                                }
                            }
                        }
                    }
                }
            } else if let Ok(bindings) = visual.Bindings() {
                if let Ok(bcount) = bindings.Size() {
                    for bidx in 0..bcount {
                        if let Ok(binding) = bindings.GetAt(bidx) {
                            if let Ok(elements) = binding.GetTextElements() {
                                if let Ok(count) = elements.Size() {
                                    for idx in 0..count {
                                        if let Ok(el) = elements.GetAt(idx) {
                                            if let Ok(text) = el.Text() {
                                                let s = text.to_string_lossy();
                                                if !s.trim().is_empty() {
                                                    text_lines.push(s);
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    Some(RawWindowsNotification {
        notification_id,
        app_id,
        app_name,
        text_lines,
        created_at_ms,
    })
}

/// Live Windows toast notification watcher forwarding newly arrived notifications as
/// in-memory [`OtpCaptureInput`] payloads. Stops cleanly on [`Self::stop`] or `Drop`.
pub struct WindowsNotificationWatcher {
    stop_flag: Arc<AtomicBool>,
    wake_tx: Option<mpsc::Sender<WatcherSignal>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

#[derive(Debug, Clone, Copy)]
enum WatcherSignal {
    #[cfg(windows)]
    NotificationAdded(u32),
    Stop,
}

impl WindowsNotificationWatcher {
    /// Attempts to start the Windows toast notification listener.
    ///
    /// Never crashes when notification access is denied, unspecified, or unavailable in an
    /// unpackaged/headless session — returns `(None, report)` so Desktop Settings can report the
    /// exact status clearly.
    pub fn try_start<F>(on_notification: F) -> (Option<Self>, NotificationStatusReport)
    where
        F: Fn(OtpCaptureInput) + Send + Sync + 'static,
    {
        #[cfg(not(windows))]
        {
            let _ = on_notification;
            (None, notification_access_status())
        }

        #[cfg(windows)]
        {
            let report = notification_access_status();
            if report.access != NotificationAccessStatus::Allowed {
                debug!(
                    access = report.access.as_str(),
                    detail = %report.detail,
                    "Windows notification OTP watcher inactive until access is allowed"
                );
                return (None, report);
            }

            let stop_flag = Arc::new(AtomicBool::new(false));
            let stop_clone = stop_flag.clone();
            let (wake_tx, wake_rx) = mpsc::channel::<WatcherSignal>();
            let event_tx = wake_tx.clone();
            let (init_tx, init_rx) = mpsc::channel::<NotificationStatusReport>();
            let callback = Arc::new(on_notification);

            let thread = match std::thread::Builder::new()
                .name("unisync-win-notif-watcher".into())
                .spawn(move || {
                    run_notification_watcher_thread(stop_clone, event_tx, wake_rx, init_tx, callback);
                }) {
                Ok(t) => t,
                Err(err) => {
                    return (
                        None,
                        NotificationStatusReport {
                            access: NotificationAccessStatus::Unavailable,
                            detail: format!("Failed starting Windows notification thread: {err}"),
                        },
                    );
                }
            };

            let startup_report = init_rx
                .recv_timeout(Duration::from_secs(3))
                .unwrap_or(report);

            if startup_report.access != NotificationAccessStatus::Allowed {
                stop_flag.store(true, Ordering::SeqCst);
                let _ = wake_tx.send(WatcherSignal::Stop);
                let _ = thread.join();
                return (None, startup_report);
            }

            info!("WindowsNotificationWatcher started (WinRT UserNotificationListener)");
            (
                Some(Self {
                    stop_flag,
                    wake_tx: Some(wake_tx),
                    thread: Some(thread),
                }),
                startup_report,
            )
        }
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        if let Some(tx) = self.wake_tx.take() {
            let _ = tx.send(WatcherSignal::Stop);
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for WindowsNotificationWatcher {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(windows)]
fn run_notification_watcher_thread(
    stop_flag: Arc<AtomicBool>,
    event_tx: mpsc::Sender<WatcherSignal>,
    wake_rx: mpsc::Receiver<WatcherSignal>,
    init_tx: mpsc::Sender<NotificationStatusReport>,
    callback: Arc<dyn Fn(OtpCaptureInput) + Send + Sync>,
) {
    let _guard = WinRtGuard::init_mta();
    let listener = match UserNotificationListener::Current() {
        Ok(l) => l,
        Err(err) => {
            let _ = init_tx.send(format_winrt_unavailable(&err));
            return;
        }
    };
    let access = match listener.GetAccessStatus() {
        Ok(status) => map_winrt_access(status),
        Err(err) => {
            let _ = init_tx.send(format_winrt_unavailable(&err));
            return;
        }
    };
    if access.access != NotificationAccessStatus::Allowed {
        let _ = init_tx.send(access);
        return;
    }

    // Seed existing toast IDs so pre-launch notifications are not re-captured as fresh OTPs.
    let mut seen = SeenNotificationIds::default();
    if let Ok(op) = listener.GetNotificationsAsync(NotificationKinds::Toast) {
        if let Ok(existing) = op.join() {
            if let Ok(count) = existing.Size() {
                for i in 0..count {
                    if let Ok(n) = existing.GetAt(i) {
                        if let Ok(id) = n.Id() {
                            seen.insert(id);
                        }
                    }
                }
            }
        }
    }

    let handler_tx = event_tx.clone();
    let handler = TypedEventHandler::<UserNotificationListener, UserNotificationChangedEventArgs>::new(
        move |_sender, args| {
            if let Some(args) = args.as_ref() {
                if let Ok(UserNotificationChangedKind::Added) = args.ChangeKind() {
                    if let Ok(id) = args.UserNotificationId() {
                        let _ = handler_tx.send(WatcherSignal::NotificationAdded(id));
                    }
                }
            }
            Ok(())
        },
    );

    let event_token = match listener.NotificationChanged(&handler) {
        Ok(token) => Some(token),
        Err(err) => {
            warn!("WinRT NotificationChanged event subscription unavailable ({err}); using polling fallback");
            None
        }
    };

    let _ = init_tx.send(access);

    while !stop_flag.load(Ordering::Relaxed) {
        match wake_rx.recv_timeout(FALLBACK_POLL_INTERVAL) {
            Ok(WatcherSignal::Stop) => break,
            Ok(WatcherSignal::NotificationAdded(id)) => {
                if seen.insert(id) {
                    if let Ok(notif) = listener.GetNotification(id) {
                        if let Some(raw) = extract_raw_notification(&notif) {
                            if let Some(input) = map_notification_to_otp_input(&raw) {
                                callback(input);
                            }
                        }
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // Safety-net sweep for newly added toast IDs in case WinRT coalesced an event.
                if let Ok(op) = listener.GetNotificationsAsync(NotificationKinds::Toast) {
                    if let Ok(list) = op.join() {
                        if let Ok(count) = list.Size() {
                            for i in 0..count {
                                if stop_flag.load(Ordering::Relaxed) {
                                    break;
                                }
                                let Ok(notif) = list.GetAt(i) else {
                                    continue;
                                };
                                let Ok(id) = notif.Id() else {
                                    continue;
                                };
                                if !seen.insert(id) {
                                    continue;
                                }
                                if let Some(raw) = extract_raw_notification(&notif) {
                                    if let Some(input) = map_notification_to_otp_input(&raw) {
                                        callback(input);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    if let Some(token) = event_token {
        let _ = listener.RemoveNotificationChanged(token);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use unisync_core::{extract_otp, OtpConfig};

    #[test]
    fn maps_phone_link_sms_toast_to_otp_capture_input_and_extracts_code() {
        let raw = RawWindowsNotification {
            notification_id: 42,
            app_id: Some("Microsoft.YourPhone_8wekyb3d8bbwe!App".into()),
            app_name: Some("Phone Link".into()),
            text_lines: vec![
                "GitHub".into(),
                "Your GitHub verification code is 482910. Valid for 5 minutes.".into(),
            ],
            created_at_ms: 1_735_000_000_000,
        };

        let input = map_notification_to_otp_input(&raw).expect("mapped OTP capture input");
        assert_eq!(input.channel, OtpChannel::Notification);
        assert_eq!(input.title.as_deref(), Some("GitHub"));
        assert_eq!(input.sender.as_deref(), Some("GitHub"));
        assert_eq!(input.app_name.as_deref(), Some("Phone Link"));
        assert_eq!(
            input.app_id.as_deref(),
            Some("Microsoft.YourPhone_8wekyb3d8bbwe!App")
        );
        assert_eq!(input.received_at_ms, 1_735_000_000_000);

        let extracted = extract_otp(&input, &OtpConfig::default()).expect("extract OTP");
        assert_eq!(extracted.normalized_code, "482910");
        assert_eq!(extracted.otp_info.channel, OtpChannel::Notification);
        assert_eq!(extracted.otp_info.service_name.as_deref(), Some("GitHub"));
    }

    #[test]
    fn maps_outlook_and_browser_toasts_and_ignores_self_or_empty_notifications() {
        let outlook = RawWindowsNotification {
            notification_id: 7,
            app_id: Some("Microsoft.OutlookForWindows_8wekyb3d8bbwe!Microsoft.OutlookforWindows".into()),
            app_name: Some("Outlook".into()),
            text_lines: vec![
                "Stripe <no-reply@stripe.com>".into(),
                "Use 739-104 to verify your login.".into(),
            ],
            created_at_ms: 1_735_000_010_000,
        };
        let input = map_notification_to_otp_input(&outlook).expect("outlook input");
        assert_eq!(input.sender.as_deref(), Some("Stripe <no-reply@stripe.com>"));
        let extracted = extract_otp(&input, &OtpConfig::default()).expect("stripe OTP");
        assert_eq!(extracted.normalized_code, "739104");

        // Self notifications from UniSync must never be captured.
        let own = RawWindowsNotification {
            notification_id: 8,
            app_id: Some("org.unisync.desktop".into()),
            app_name: Some("UniSync".into()),
            text_lines: vec!["Code 482910 arrived".into()],
            created_at_ms: 1_735_000_020_000,
        };
        assert!(map_notification_to_otp_input(&own).is_none());

        // Blank/whitespace-only notifications are ignored cleanly.
        let empty = RawWindowsNotification {
            notification_id: 9,
            app_id: Some("SomeApp".into()),
            app_name: Some("SomeApp".into()),
            text_lines: vec!["   ".into(), "\n".into()],
            created_at_ms: 0,
        };
        assert!(map_notification_to_otp_input(&empty).is_none());
    }

    #[test]
    fn filetime_conversion_and_seen_id_ring_buffer_are_bounded() {
        // 2025-01-01T00:00:00Z = 1_735_689_600_000 ms
        let expected_ms: u64 = 1_735_689_600_000;
        let ticks = WINDOWS_EPOCH_OFFSET_100NS + (expected_ms as i64) * TICKS_PER_MS;
        assert_eq!(filetime_100ns_to_unix_ms(ticks), expected_ms);
        assert_eq!(filetime_100ns_to_unix_ms(0), 0);

        let mut seen = SeenNotificationIds::default();
        assert!(seen.insert(1));
        assert!(!seen.insert(1));
        for id in 2..=(MAX_SEEN_NOTIFICATION_IDS as u32 + 5) {
            assert!(seen.insert(id));
        }
        assert!(seen.set.len() <= MAX_SEEN_NOTIFICATION_IDS);
        // Oldest ID (1) was evicted so bounded memory holds.
        assert!(seen.insert(1));
    }

    #[test]
    fn notification_access_status_never_panics_in_unpackaged_or_headless_tests() {
        let report = notification_access_status();
        assert!(!report.detail.is_empty());
        assert!(matches!(
            report.access,
            NotificationAccessStatus::Allowed
                | NotificationAccessStatus::Denied
                | NotificationAccessStatus::Unspecified
                | NotificationAccessStatus::Unavailable
        ));
    }
}
