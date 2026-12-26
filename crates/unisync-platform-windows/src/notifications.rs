//! Windows WinRT `UserNotificationListener` outbound OTP capture bridge.
//!
//! Privacy & safety invariants:
//! - Notification bodies are inspected strictly in memory via callback (`OtpCaptureInput`)
//!   and NEVER written to disk or transmitted by this module.
//! - Gracefully handles unpackaged Win32 runs, older Windows versions, headless sessions,
//!   and denied notification permissions without ever panicking or crashing the host app.

use serde::{Deserialize, Serialize};
#[cfg(any(windows, test))]
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
#[cfg(any(windows, test))]
use std::time::{Duration, Instant};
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
    KnownNotificationBindings, NotificationBinding, NotificationKinds, UserNotification,
    UserNotificationChangedEventArgs, UserNotificationChangedKind,
};
#[cfg(windows)]
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};

/// Unix epoch (1970-01-01T00:00:00Z) in Windows FILETIME 100-nanosecond ticks since 1601-01-01.
const WINDOWS_EPOCH_OFFSET_100NS: i64 = 116_444_736_000_000_000;
const TICKS_PER_MS: i64 = 10_000;
#[cfg(any(windows, test))]
const MAX_SEEN_NOTIFICATION_IDS: usize = 512;
/// Maximum number of failed or empty text-extraction attempts for a single notification ID
/// before suppressing it so permanently unreadable or non-text toasts never spin polling sweeps.
#[cfg(any(windows, test))]
const MAX_EXTRACTION_ATTEMPTS: u8 = 4;
#[cfg(any(windows, test))]
const FALLBACK_POLL_INTERVAL: Duration = Duration::from_millis(1500);
#[cfg(any(windows, test))]
const MAX_RECONNECT_BACKOFF: Duration = Duration::from_secs(15);
#[cfg(any(windows, test))]
const RECONNECT_ERROR_THRESHOLD: u32 = 3;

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

/// Bounded FIFO deduplication ring and bounded retry tracker for WinRT notification IDs.
#[cfg(any(windows, test))]
#[derive(Debug, Default)]
struct SeenNotificationIds {
    set: HashSet<u32>,
    order: VecDeque<u32>,
    extraction_failures: HashMap<u32, u8>,
    failure_order: VecDeque<u32>,
}

#[cfg(any(windows, test))]
impl SeenNotificationIds {
    fn contains(&self, id: u32) -> bool {
        self.set.contains(&id)
    }

    fn insert(&mut self, id: u32) -> bool {
        self.clear_extraction_failures(id);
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

    #[cfg(test)]
    fn extraction_failure_count(&self, id: u32) -> u8 {
        self.extraction_failures.get(&id).copied().unwrap_or(0)
    }

    fn clear_extraction_failures(&mut self, id: u32) {
        if self.extraction_failures.remove(&id).is_some() {
            if let Some(pos) = self.failure_order.iter().position(|&x| x == id) {
                self.failure_order.remove(pos);
            }
        }
    }

    /// Records a failed or empty text-extraction attempt for `id`.
    ///
    /// Returns `(attempts, suppressed)`:
    /// - While `attempts < MAX_EXTRACTION_ATTEMPTS`, `id` remains unseen (`suppressed = false`)
    ///   so subsequent polling sweeps retry extraction.
    /// - Once `attempts >= MAX_EXTRACTION_ATTEMPTS`, `id` is permanently marked seen
    ///   (`suppressed = true`) and cleared from the pending retry map.
    fn record_extraction_failure(&mut self, id: u32) -> (u8, bool) {
        if self.set.contains(&id) {
            return (MAX_EXTRACTION_ATTEMPTS, true);
        }
        let next = self
            .extraction_failures
            .get(&id)
            .copied()
            .unwrap_or(0)
            .saturating_add(1);
        if next >= MAX_EXTRACTION_ATTEMPTS {
            self.insert(id);
            return (next, true);
        }
        let is_new = self.extraction_failures.insert(id, next).is_none();
        if is_new {
            self.failure_order.push_back(id);
            while self.failure_order.len() > MAX_SEEN_NOTIFICATION_IDS {
                if let Some(evicted) = self.failure_order.pop_front() {
                    self.extraction_failures.remove(&evicted);
                }
            }
        }
        (next, false)
    }
}

/// Returns `true` for WinRT / RPC transport disconnect HRESULTs indicating that `WpnUserService`
/// or Explorer restarted and the cached `UserNotificationListener` proxy is dead.
#[cfg(any(windows, test))]
fn is_rpc_disconnect_hresult(code: u32) -> bool {
    matches!(
        code,
        0x8001_0108 // RPC_E_DISCONNECTED
            | 0x8007_06BA // RPC_S_SERVER_UNAVAILABLE
            | 0x8007_06BE // RPC_S_CALL_FAILED
            | 0x8007_06BF // RPC_S_CALL_FAILED_DNE
    )
}

/// Returns `true` for WinRT / RPC disconnect HRESULTs indicating that `WpnUserService` or
/// Explorer restarted and the cached `UserNotificationListener` proxy must be re-acquired.
#[cfg(any(windows, test))]
fn is_reconnectable_winrt_hresult(code: u32) -> bool {
    is_rpc_disconnect_hresult(code) || code == 0x8007_0490 // ERROR_NOT_FOUND / stale COM channel
}

/// Pure-Rust health & reconnect state machine for the Windows notification listener loop.
///
/// Tracks consecutive WinRT/RPC errors and computes bounded interruptible polling/backoff
/// intervals so transient `WpnUserService` restarts never silently wedge OTP capture.
#[cfg(any(windows, test))]
#[derive(Debug, Clone, Default)]
struct NotificationListenerHealth {
    consecutive_errors: u32,
    reconnect_needed: bool,
    retry_reconnect_at: Option<Instant>,
}

#[cfg(any(windows, test))]
impl NotificationListenerHealth {
    fn record_success(&mut self) {
        self.consecutive_errors = 0;
        self.reconnect_needed = false;
    }

    /// Records a WinRT failure HRESULT and returns `true` when the listener proxy should be
    /// re-acquired and its `NotificationChanged` event handler re-subscribed.
    fn record_error(&mut self, hresult: u32) -> bool {
        self.consecutive_errors = self.consecutive_errors.saturating_add(1);
        if is_reconnectable_winrt_hresult(hresult)
            || self.consecutive_errors >= RECONNECT_ERROR_THRESHOLD
        {
            self.reconnect_needed = true;
        }
        self.reconnect_needed
    }

    fn needs_reconnect(&self) -> bool {
        self.reconnect_needed
    }

    fn reconnect_due(&self, now: Instant) -> bool {
        self.needs_reconnect() && self.retry_reconnect_at.is_none_or(|retry| now >= retry)
    }

    fn reconnect_failed(&mut self, code: u32, now: Instant) {
        self.record_error(code);
        // Queued callbacks can still succeed or fail on the old proxy. Neither
        // may advance the next attempt to acquire a replacement listener.
        self.retry_reconnect_at = Some(now + self.next_poll_interval());
    }

    fn next_poll_interval(&self) -> Duration {
        if self.consecutive_errors == 0 {
            return FALLBACK_POLL_INTERVAL;
        }
        let shift = self.consecutive_errors.saturating_sub(1).min(4);
        let scaled_ms = (FALLBACK_POLL_INTERVAL.as_millis() as u64).saturating_mul(1u64 << shift);
        Duration::from_millis(scaled_ms.min(MAX_RECONNECT_BACKOFF.as_millis() as u64))
    }
}

/// Error phase when reading a WinRT notification by ID.
#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NotificationReadError {
    /// `UserNotificationListener::GetNotification(id)` failed before a `UserNotification` proxy
    /// was obtained; leaves `id` unseen without consuming text-extraction retry budget.
    LookupFailed(u32),
    /// A `UserNotification` proxy was obtained, but reading WinRT visual/binding/text elements
    /// failed transiently or permanently.
    TextExtractionFailed(u32),
}

/// Result of attempting to read and process a single WinRT notification ID.
#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NotificationProcessOutcome {
    /// `id` was already marked seen (previously delivered, ignored as self, or suppressed).
    AlreadySeen,
    /// Text extraction succeeded and a non-self `OtpCaptureInput` was delivered.
    Delivered,
    /// Notification originated from UniSync itself and was marked seen immediately.
    IgnoredSelf,
    /// Notification had no readable text yet (e.g. partial/in-flight or image-only toast).
    /// `suppressed` becomes `true` once `attempts` reaches [`MAX_EXTRACTION_ATTEMPTS`].
    DeferredEmpty { attempts: u8, suppressed: bool },
    /// WinRT text extraction failed with `hresult`.
    /// `suppressed` becomes `true` once `attempts` reaches [`MAX_EXTRACTION_ATTEMPTS`].
    ExtractionFailed {
        hresult: u32,
        attempts: u8,
        suppressed: bool,
    },
    /// `GetNotification(id)` failed before text extraction could run; `id` remains unseen.
    LookupFailed(u32),
}

/// Pure delivery decision helper enforcing the critical invariant that a notification ID is ONLY
/// permanently recorded in [`SeenNotificationIds`] once text extraction succeeds (or for UniSync
/// self-notifications, or after exhausting [`MAX_EXTRACTION_ATTEMPTS`] on permanently unreadable
/// or empty notifications).
///
/// If WinRT transiently fails `GetNotification(id)` or subsequent WinRT text extraction (e.g.
/// partial/in-flight toast XML binding or transient RPC glitch), leaving `id` unseen ensures the
/// next fallback sweep retries and delivers the OTP instead of permanently dropping it.
#[cfg(any(windows, test))]
fn process_notification_read<F>(
    seen: &mut SeenNotificationIds,
    id: u32,
    read: impl FnOnce(u32) -> Result<RawWindowsNotification, NotificationReadError>,
    on_input: &mut F,
) -> NotificationProcessOutcome
where
    F: FnMut(OtpCaptureInput),
{
    if seen.contains(id) {
        return NotificationProcessOutcome::AlreadySeen;
    }
    let raw = match read(id) {
        Ok(raw) => raw,
        Err(NotificationReadError::LookupFailed(hresult)) => {
            return NotificationProcessOutcome::LookupFailed(hresult);
        }
        Err(NotificationReadError::TextExtractionFailed(hresult)) => {
            let (attempts, suppressed) = seen.record_extraction_failure(id);
            return NotificationProcessOutcome::ExtractionFailed {
                hresult,
                attempts,
                suppressed,
            };
        }
    };

    if is_self_notification_app(raw.app_id.as_deref(), raw.app_name.as_deref()) {
        seen.insert(id);
        return NotificationProcessOutcome::IgnoredSelf;
    }

    if let Some(input) = map_notification_to_otp_input(&raw) {
        seen.insert(id);
        on_input(input);
        NotificationProcessOutcome::Delivered
    } else {
        let (attempts, suppressed) = seen.record_extraction_failure(id);
        NotificationProcessOutcome::DeferredEmpty {
            attempts,
            suppressed,
        }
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
fn extract_binding_text_lines(
    binding: &NotificationBinding,
    out: &mut Vec<String>,
) -> Result<(), u32> {
    let elements = binding.GetTextElements().map_err(|e| e.code().0 as u32)?;
    let count = elements.Size().map_err(|e| e.code().0 as u32)?;
    for idx in 0..count {
        let el = elements.GetAt(idx).map_err(|e| e.code().0 as u32)?;
        let text = el.Text().map_err(|e| e.code().0 as u32)?;
        let s = text.to_string_lossy();
        if !s.trim().is_empty() {
            out.push(s);
        }
    }
    Ok(())
}

#[cfg(windows)]
fn extract_raw_notification(notif: &UserNotification) -> Result<RawWindowsNotification, u32> {
    let notification_id = notif.Id().map_err(|e| e.code().0 as u32)?;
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

    let inner = notif.Notification().map_err(|e| e.code().0 as u32)?;
    let visual = inner.Visual().map_err(|e| e.code().0 as u32)?;

    let mut text_lines = Vec::new();
    let toast_binding = KnownNotificationBindings::ToastGeneric()
        .ok()
        .and_then(|template| visual.GetBinding(&template).ok());
    if let Some(binding) = toast_binding {
        extract_binding_text_lines(&binding, &mut text_lines)?;
    }
    if text_lines.is_empty() {
        let bindings = visual.Bindings().map_err(|e| e.code().0 as u32)?;
        let bcount = bindings.Size().map_err(|e| e.code().0 as u32)?;
        for bidx in 0..bcount {
            let binding = bindings.GetAt(bidx).map_err(|e| e.code().0 as u32)?;
            extract_binding_text_lines(&binding, &mut text_lines)?;
        }
    }

    Ok(RawWindowsNotification {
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

// A zero-duration recv_timeout still consumes a queued message. Give an
// overdue sweep priority even when pushes keep the channel continuously full.
#[cfg(any(windows, test))]
fn receive_before_sweep<T>(
    rx: &mpsc::Receiver<T>,
    now: Instant,
    deadline: Instant,
) -> Result<T, mpsc::RecvTimeoutError> {
    if now >= deadline {
        return Err(mpsc::RecvTimeoutError::Timeout);
    }
    rx.recv_timeout(deadline - now)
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
fn invoke_callback_safely(
    callback: &Arc<dyn Fn(OtpCaptureInput) + Send + Sync>,
    input: OtpCaptureInput,
) {
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| callback(input))).is_err() {
        warn!("WindowsNotificationWatcher callback panicked; keeping watcher alive");
    }
}

#[cfg(windows)]
fn attach_listener_event(
    listener: &UserNotificationListener,
    event_tx: &mpsc::Sender<WatcherSignal>,
) -> Option<i64> {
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
    match listener.NotificationChanged(&handler) {
        Ok(token) => Some(token),
        Err(err) => {
            warn!("WinRT NotificationChanged event subscription unavailable ({err}); using polling fallback");
            None
        }
    }
}

#[cfg(windows)]
fn reconnect_notification_listener(
    event_tx: &mpsc::Sender<WatcherSignal>,
) -> Result<(UserNotificationListener, Option<i64>), u32> {
    let listener = UserNotificationListener::Current().map_err(|e| e.code().0 as u32)?;
    let status = listener.GetAccessStatus().map_err(|e| e.code().0 as u32)?;
    if status != UserNotificationListenerAccessStatus::Allowed {
        return Err(0x8007_0005); // E_ACCESSDENIED
    }
    let token = attach_listener_event(&listener, event_tx);
    Ok((listener, token))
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
    let mut listener = match UserNotificationListener::Current() {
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

    let mut event_token = attach_listener_event(&listener, &event_tx);
    let mut health = NotificationListenerHealth::default();
    let mut next_sweep = Instant::now() + health.next_poll_interval();

    let _ = init_tx.send(access);

    while !stop_flag.load(Ordering::Acquire) {
        if health.reconnect_due(Instant::now()) {
            if let Some(old_token) = event_token.take() {
                let _ = listener.RemoveNotificationChanged(old_token);
            }
            match reconnect_notification_listener(&event_tx) {
                Ok((new_listener, new_token)) => {
                    listener = new_listener;
                    event_token = new_token;
                    health = NotificationListenerHealth::default();
                    info!(
                        push_subscribed = event_token.is_some(),
                        "reconnected WinRT UserNotificationListener"
                    );
                }
                Err(code) => {
                    health.reconnect_failed(code, Instant::now());
                    debug!(
                        hresult = format_args!("0x{code:08X}"),
                        backoff_ms = health.next_poll_interval().as_millis() as u64,
                        "WinRT UserNotificationListener reconnect failed; will retry"
                    );
                }
            }
        }

        let now = Instant::now();
        // A recovered listener can shorten backoff, but pushes never defer a sweep.
        next_sweep = next_sweep.min(now + health.next_poll_interval());
        match receive_before_sweep(&wake_rx, now, next_sweep) {
            Ok(WatcherSignal::Stop) => break,
            Ok(WatcherSignal::NotificationAdded(id)) => {
                let mut dispatch =
                    |input: OtpCaptureInput| invoke_callback_safely(&callback, input);
                match process_notification_read(
                    &mut seen,
                    id,
                    |notif_id| {
                        let notif = listener
                            .GetNotification(notif_id)
                            .map_err(|e| NotificationReadError::LookupFailed(e.code().0 as u32))?;
                        extract_raw_notification(&notif)
                            .map_err(NotificationReadError::TextExtractionFailed)
                    },
                    &mut dispatch,
                ) {
                    NotificationProcessOutcome::AlreadySeen => {}
                    NotificationProcessOutcome::Delivered
                    | NotificationProcessOutcome::IgnoredSelf => {
                        health.record_success();
                    }
                    NotificationProcessOutcome::DeferredEmpty {
                        attempts,
                        suppressed,
                    } => {
                        health.record_success();
                        debug!(
                            notification_id = id,
                            attempts,
                            suppressed,
                            "WinRT push toast had no readable text yet; leaving unseen unless retry cap reached"
                        );
                    }
                    NotificationProcessOutcome::ExtractionFailed {
                        hresult,
                        attempts,
                        suppressed,
                    } => {
                        let reconnect = if is_rpc_disconnect_hresult(hresult) {
                            health.record_error(hresult)
                        } else {
                            false
                        };
                        debug!(
                            notification_id = id,
                            hresult = format_args!("0x{hresult:08X}"),
                            attempts,
                            suppressed,
                            reconnect,
                            "WinRT toast text extraction failed; keeping ID unseen until retry cap"
                        );
                    }
                    NotificationProcessOutcome::LookupFailed(code) => {
                        let reconnect = health.record_error(code);
                        debug!(
                            notification_id = id,
                            hresult = format_args!("0x{code:08X}"),
                            reconnect,
                            "transient GetNotification failure; keeping ID unseen for sweep retry"
                        );
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // Safety-net sweep for newly added toast IDs in case WinRT coalesced an event
                // or a prior push lookup / text extraction transiently failed.
                let sweep_res: Result<(), u32> = (|| {
                    let op = listener
                        .GetNotificationsAsync(NotificationKinds::Toast)
                        .map_err(|e| e.code().0 as u32)?;
                    let list = op.join().map_err(|e| e.code().0 as u32)?;
                    let count = list.Size().map_err(|e| e.code().0 as u32)?;
                    for i in 0..count {
                        if stop_flag.load(Ordering::Acquire) {
                            break;
                        }
                        let notif = match list.GetAt(i) {
                            Ok(n) => n,
                            Err(err) => {
                                let code = err.code().0 as u32;
                                if is_rpc_disconnect_hresult(code) {
                                    return Err(code);
                                }
                                continue;
                            }
                        };
                        let id = match notif.Id() {
                            Ok(id) => id,
                            Err(err) => {
                                let code = err.code().0 as u32;
                                if is_rpc_disconnect_hresult(code) {
                                    return Err(code);
                                }
                                continue;
                            }
                        };
                        let mut dispatch =
                            |input: OtpCaptureInput| invoke_callback_safely(&callback, input);
                        match process_notification_read(
                            &mut seen,
                            id,
                            |_| {
                                extract_raw_notification(&notif)
                                    .map_err(NotificationReadError::TextExtractionFailed)
                            },
                            &mut dispatch,
                        ) {
                            NotificationProcessOutcome::AlreadySeen
                            | NotificationProcessOutcome::Delivered
                            | NotificationProcessOutcome::IgnoredSelf => {}
                            NotificationProcessOutcome::DeferredEmpty {
                                attempts,
                                suppressed,
                            } => {
                                debug!(
                                    notification_id = id,
                                    attempts,
                                    suppressed,
                                    "WinRT sweep toast had no readable text yet"
                                );
                            }
                            NotificationProcessOutcome::ExtractionFailed {
                                hresult,
                                attempts,
                                suppressed,
                            } => {
                                debug!(
                                    notification_id = id,
                                    hresult = format_args!("0x{hresult:08X}"),
                                    attempts,
                                    suppressed,
                                    "WinRT sweep toast text extraction failed"
                                );
                                if is_rpc_disconnect_hresult(hresult) {
                                    return Err(hresult);
                                }
                            }
                            NotificationProcessOutcome::LookupFailed(hresult) => {
                                return Err(hresult);
                            }
                        }
                    }
                    Ok(())
                })();

                match sweep_res {
                    Ok(()) => {
                        health.record_success();
                        // If push subscription wasn't available initially, opportunistically re-attach.
                        if event_token.is_none() {
                            event_token = attach_listener_event(&listener, &event_tx);
                            if event_token.is_some() {
                                info!("re-attached WinRT NotificationChanged event subscription");
                            }
                        }
                    }
                    Err(code) => {
                        let reconnect = health.record_error(code);
                        debug!(
                            hresult = format_args!("0x{code:08X}"),
                            consecutive_errors = health.consecutive_errors,
                            reconnect,
                            "WinRT notification sweep failed"
                        );
                    }
                }
                next_sweep = Instant::now() + health.next_poll_interval();
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    if let Some(token) = event_token.take() {
        let _ = listener.RemoveNotificationChanged(token);
    }
    // Explicitly release WinRT listener proxy BEFORE `_guard` drops and calls `RoUninitialize()`.
    drop(listener);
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

    #[test]
    fn transient_notification_fetch_failure_keeps_id_unseen_until_retry_succeeds() {
        let mut seen = SeenNotificationIds::default();
        let mut delivered = Vec::new();

        // Attempt 1: transient WinRT GetNotification failure must NOT mark id=99 as seen!
        let outcome = process_notification_read(
            &mut seen,
            99,
            |_| Err(NotificationReadError::LookupFailed(0x8000_4005)),
            &mut |input| delivered.push(input),
        );
        assert_eq!(
            outcome,
            NotificationProcessOutcome::LookupFailed(0x8000_4005)
        );
        assert!(!seen.contains(99));
        assert_eq!(seen.extraction_failure_count(99), 0);
        assert!(delivered.is_empty());

        // Attempt 2: sweep/retry succeeds -> delivers OTP AND marks id=99 as seen.
        let ok = process_notification_read(
            &mut seen,
            99,
            |id| {
                Ok(RawWindowsNotification {
                    notification_id: id,
                    app_id: Some("Microsoft.YourPhone_8wekyb3d8bbwe!App".into()),
                    app_name: Some("Phone Link".into()),
                    text_lines: vec![
                        "GitHub".into(),
                        "Your verification code is 654321".into(),
                    ],
                    created_at_ms: 1_735_000_030_000,
                })
            },
            &mut |input| delivered.push(input),
        );
        assert_eq!(ok, NotificationProcessOutcome::Delivered);
        assert!(seen.contains(99));
        assert_eq!(seen.extraction_failure_count(99), 0);
        assert_eq!(delivered.len(), 1);

        // Attempt 3: duplicate sweep for id=99 is skipped without re-querying WinRT or re-delivering.
        let dup = process_notification_read(
            &mut seen,
            99,
            |_| panic!("already-seen notification ID must not re-query WinRT"),
            &mut |input| delivered.push(input),
        );
        assert_eq!(dup, NotificationProcessOutcome::AlreadySeen);
        assert_eq!(delivered.len(), 1);
    }

    #[test]
    fn transient_text_extraction_failure_recovers_on_retry_and_delivers_otp() {
        let mut seen = SeenNotificationIds::default();
        let mut delivered = Vec::new();

        // Attempt 1: GetNotification(101) succeeded, but WinRT visual/text extraction failed
        // transiently (e.g. RPC glitch or in-flight toast). ID MUST remain unseen.
        let step1 = process_notification_read(
            &mut seen,
            101,
            |_| Err(NotificationReadError::TextExtractionFailed(0x8000_4005)),
            &mut |input| delivered.push(input),
        );
        assert_eq!(
            step1,
            NotificationProcessOutcome::ExtractionFailed {
                hresult: 0x8000_4005,
                attempts: 1,
                suppressed: false,
            }
        );
        assert!(!seen.contains(101));
        assert_eq!(seen.extraction_failure_count(101), 1);
        assert!(delivered.is_empty());

        // Attempt 2: toast XML binding is still hydrating and transiently yields empty text.
        // ID MUST still remain unseen below the retry cap.
        let step2 = process_notification_read(
            &mut seen,
            101,
            |id| {
                Ok(RawWindowsNotification {
                    notification_id: id,
                    app_id: Some("Microsoft.YourPhone_8wekyb3d8bbwe!App".into()),
                    app_name: Some("Phone Link".into()),
                    text_lines: vec!["   ".into()],
                    created_at_ms: 1_735_000_040_000,
                })
            },
            &mut |input| delivered.push(input),
        );
        assert_eq!(
            step2,
            NotificationProcessOutcome::DeferredEmpty {
                attempts: 2,
                suppressed: false,
            }
        );
        assert!(!seen.contains(101));
        assert_eq!(seen.extraction_failure_count(101), 2);
        assert!(delivered.is_empty());

        // Attempt 3: next polling tick extracts the full toast text -> delivers OTP, marks ID seen,
        // and clears pending failure tracking.
        let step3 = process_notification_read(
            &mut seen,
            101,
            |id| {
                Ok(RawWindowsNotification {
                    notification_id: id,
                    app_id: Some("Microsoft.YourPhone_8wekyb3d8bbwe!App".into()),
                    app_name: Some("Phone Link".into()),
                    text_lines: vec![
                        "GitHub".into(),
                        "Your login verification code is 819203".into(),
                    ],
                    created_at_ms: 1_735_000_040_000,
                })
            },
            &mut |input| delivered.push(input),
        );
        assert_eq!(step3, NotificationProcessOutcome::Delivered);
        assert!(seen.contains(101));
        assert_eq!(seen.extraction_failure_count(101), 0);
        assert_eq!(delivered.len(), 1);
        let extracted =
            extract_otp(&delivered[0], &OtpConfig::default()).expect("extract recovered OTP");
        assert_eq!(extracted.normalized_code, "819203");

        // Attempt 4: already seen, never queried again.
        let step4 = process_notification_read(
            &mut seen,
            101,
            |_| panic!("recovered notification ID must not re-query WinRT"),
            &mut |input| delivered.push(input),
        );
        assert_eq!(step4, NotificationProcessOutcome::AlreadySeen);
        assert_eq!(delivered.len(), 1);
    }

    #[test]
    fn permanently_failing_text_extraction_hits_retry_cap_and_is_suppressed() {
        let mut seen = SeenNotificationIds::default();
        let mut delivered = Vec::new();

        for expected_attempt in 1..MAX_EXTRACTION_ATTEMPTS {
            let outcome = process_notification_read(
                &mut seen,
                202,
                |_| Err(NotificationReadError::TextExtractionFailed(0x8007_000E)),
                &mut |input| delivered.push(input),
            );
            assert_eq!(
                outcome,
                NotificationProcessOutcome::ExtractionFailed {
                    hresult: 0x8007_000E,
                    attempts: expected_attempt,
                    suppressed: false,
                }
            );
            assert!(!seen.contains(202));
            assert_eq!(seen.extraction_failure_count(202), expected_attempt);
        }

        // Final retry reaches MAX_EXTRACTION_ATTEMPTS -> permanently suppressed and cleared from
        // pending failure tracking so polling sweeps never spin forever.
        let final_outcome = process_notification_read(
            &mut seen,
            202,
            |_| Err(NotificationReadError::TextExtractionFailed(0x8007_000E)),
            &mut |input| delivered.push(input),
        );
        assert_eq!(
            final_outcome,
            NotificationProcessOutcome::ExtractionFailed {
                hresult: 0x8007_000E,
                attempts: MAX_EXTRACTION_ATTEMPTS,
                suppressed: true,
            }
        );
        assert!(seen.contains(202));
        assert_eq!(seen.extraction_failure_count(202), 0);
        assert!(delivered.is_empty());

        // Subsequent sweep tick must short-circuit without invoking WinRT again.
        let skipped = process_notification_read(
            &mut seen,
            202,
            |_| panic!("suppressed notification ID must not re-query WinRT"),
            &mut |input| delivered.push(input),
        );
        assert_eq!(skipped, NotificationProcessOutcome::AlreadySeen);
        assert!(delivered.is_empty());
    }

    #[test]
    fn permanently_empty_notification_hits_retry_cap_while_self_toast_is_marked_immediately() {
        let mut seen = SeenNotificationIds::default();
        let mut delivered = Vec::new();

        // Permanently non-text / empty toast stays unseen until the bounded retry cap, then is
        // suppressed so polling stops retrying it.
        for expected_attempt in 1..MAX_EXTRACTION_ATTEMPTS {
            let outcome = process_notification_read(
                &mut seen,
                303,
                |id| {
                    Ok(RawWindowsNotification {
                        notification_id: id,
                        app_id: Some("ImageOnlyApp".into()),
                        app_name: Some("ImageOnlyApp".into()),
                        text_lines: vec![],
                        created_at_ms: 1_735_000_050_000,
                    })
                },
                &mut |input| delivered.push(input),
            );
            assert_eq!(
                outcome,
                NotificationProcessOutcome::DeferredEmpty {
                    attempts: expected_attempt,
                    suppressed: false,
                }
            );
            assert!(!seen.contains(303));
        }

        let capped = process_notification_read(
            &mut seen,
            303,
            |id| {
                Ok(RawWindowsNotification {
                    notification_id: id,
                    app_id: Some("ImageOnlyApp".into()),
                    app_name: Some("ImageOnlyApp".into()),
                    text_lines: vec![],
                    created_at_ms: 1_735_000_050_000,
                })
            },
            &mut |input| delivered.push(input),
        );
        assert_eq!(
            capped,
            NotificationProcessOutcome::DeferredEmpty {
                attempts: MAX_EXTRACTION_ATTEMPTS,
                suppressed: true,
            }
        );
        assert!(seen.contains(303));
        assert_eq!(seen.extraction_failure_count(303), 0);

        let skipped = process_notification_read(
            &mut seen,
            303,
            |_| panic!("suppressed empty notification must not re-query WinRT"),
            &mut |input| delivered.push(input),
        );
        assert_eq!(skipped, NotificationProcessOutcome::AlreadySeen);

        // UniSync's own self-notifications are ignored and marked seen on attempt 1 without retries.
        let self_outcome = process_notification_read(
            &mut seen,
            304,
            |id| {
                Ok(RawWindowsNotification {
                    notification_id: id,
                    app_id: Some("org.unisync.desktop".into()),
                    app_name: Some("UniSync".into()),
                    text_lines: vec![],
                    created_at_ms: 1_735_000_055_000,
                })
            },
            &mut |input| delivered.push(input),
        );
        assert_eq!(self_outcome, NotificationProcessOutcome::IgnoredSelf);
        assert!(seen.contains(304));
        assert_eq!(seen.extraction_failure_count(304), 0);
        assert!(delivered.is_empty());

        // Pending failure map remains strictly bounded even if failed toasts are dismissed before
        // reaching MAX_EXTRACTION_ATTEMPTS.
        for id in 1_000..(1_000 + MAX_SEEN_NOTIFICATION_IDS as u32 + 25) {
            let _ = seen.record_extraction_failure(id);
        }
        assert!(seen.extraction_failures.len() <= MAX_SEEN_NOTIFICATION_IDS);
        assert_eq!(seen.extraction_failures.len(), seen.failure_order.len());
    }

    #[test]
    fn queued_pushes_cannot_bypass_failed_reconnect_backoff() {
        let mut health = NotificationListenerHealth::default();
        let now = Instant::now();
        let disconnect = 0x8001_0108;
        assert!(health.record_error(disconnect));
        assert!(health.reconnect_due(now));
        health.reconnect_failed(disconnect, now);
        let retry = now + Duration::from_secs(3);
        for _ in 0..100 {
            health.record_error(disconnect);
            assert!(!health.reconnect_due(retry - Duration::from_millis(1)));
        }
        assert!(health.reconnect_due(retry));
        health.reconnect_failed(disconnect, retry);
        health.record_success();
        assert!(health.record_error(disconnect));
        assert!(!health.reconnect_due(retry + FALLBACK_POLL_INTERVAL));
        assert!(health.reconnect_due(retry + MAX_RECONNECT_BACKOFF));
    }

    #[test]
    fn queued_pushes_cannot_starve_a_due_notification_sweep() {
        let (tx, rx) = mpsc::channel();
        let start = Instant::now();
        let deadline = start + FALLBACK_POLL_INTERVAL;
        for id in 0..4 {
            tx.send(id).unwrap();
        }
        assert_eq!(receive_before_sweep(&rx, start, deadline), Ok(0));
        assert_eq!(
            receive_before_sweep(&rx, deadline - Duration::from_millis(1), deadline),
            Ok(1)
        );
        for now in [deadline, deadline + Duration::from_millis(1)] {
            assert_eq!(
                receive_before_sweep(&rx, now, deadline),
                Err(mpsc::RecvTimeoutError::Timeout)
            );
        }
        // The forced poll must not discard any pending pushes.
        let next = deadline + FALLBACK_POLL_INTERVAL;
        assert_eq!(receive_before_sweep(&rx, deadline, next), Ok(2));
        assert_eq!(receive_before_sweep(&rx, deadline, next), Ok(3));
    }

    #[test]
    fn notification_listener_health_triggers_reconnect_and_bounds_backoff() {
        let mut health = NotificationListenerHealth::default();
        assert!(!health.needs_reconnect());
        assert_eq!(health.next_poll_interval(), FALLBACK_POLL_INTERVAL);

        // Ordinary transient error does not immediately reconnect until threshold is reached.
        assert!(!health.record_error(0x8000_4005));
        assert_eq!(health.next_poll_interval(), Duration::from_millis(1500));
        assert!(!health.record_error(0x8000_4005));
        assert_eq!(health.next_poll_interval(), Duration::from_millis(3000));
        assert!(health.record_error(0x8000_4005));
        assert_eq!(health.next_poll_interval(), Duration::from_millis(6000));

        // Repeated failures cap strictly at MAX_RECONNECT_BACKOFF.
        for _ in 0..10 {
            assert!(health.record_error(0x8000_4005));
        }
        assert_eq!(health.next_poll_interval(), MAX_RECONNECT_BACKOFF);

        // Recovery resets consecutive errors and polling interval.
        health.record_success();
        assert!(!health.needs_reconnect());
        assert_eq!(health.next_poll_interval(), FALLBACK_POLL_INTERVAL);

        // RPC disconnect HRESULTs (e.g. WpnUserService restart) trigger immediate reconnect.
        for rpc_code in [0x8001_0108, 0x8007_06BA, 0x8007_06BE, 0x8007_06BF] {
            let mut h = NotificationListenerHealth::default();
            assert!(
                h.record_error(rpc_code),
                "expected immediate reconnect for HRESULT 0x{rpc_code:08X}"
            );
            assert!(h.needs_reconnect());
        }
    }
}
