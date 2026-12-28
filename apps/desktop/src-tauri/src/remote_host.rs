//! Bounded, non-reentrant desktop host adapter for opt-in personal remote computer controls (PRO-86).
//!
//! # Concurrency & Security Invariants
//! - `RemoteHostControlDelegate::settings` and `RemoteHostControlDelegate::apply` execute
//!   synchronously on a blocking worker while `UniSyncEngine` holds `remote_control.host` and
//!   `circle.read()`.
//! - By construction, [`DesktopRemoteHostAdapter`] and [`TauriRemoteHostBackend`] NEVER store
//!   `Arc<UniSyncEngine>` or `Arc<AppState>` and NEVER call `refresh_tray` directly, making
//!   engine re-entry structurally impossible.
//! - Tray refreshes are dispatched asynchronously via a non-blocking [`tokio::sync::Notify`],
//!   and every blocking OS / Tauri call checks the shared `shutting_down` atomic flag first so
//!   shutdown never deadlocks against an in-flight remote operation.
//! - Zero secrets, tokens, passphrases, MCP addresses/tokens, filesystem paths, plugin scripts,
//!   or raw clipboard contents ever appear in [`RemoteHostSettings`], [`LocalOnlyStatus`],
//!   emitted events, or returned errors.

use crate::hotkeys::{
    self, HotkeyPrefs, HotkeyPresetId, HotkeyRegistrationReport, TargetPlatform,
};
use crate::native_security;
use crate::v5_commands::dtos::{RemoteSettingsChangedEventDto, EVENT_REMOTE_SETTINGS_CHANGED};
use crate::{
    lock_unpoisoned, read_unpoisoned, write_desktop_prefs_to_dir, write_unpoisoned, DesktopPrefs,
};
use serde::Deserialize;
use std::collections::HashMap;
use std::fmt;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tauri::{AppHandle, Emitter};
use tracing::warn;
use unisync_core::{
    RemoteHostActivity, RemoteHostChange, RemoteHostControlDelegate, RemoteHostError, RemoteHostSettings,
};
use unisync_protocol::{
    LocalOnlyCapability, LocalOnlyStatus, RemoteDisplaySession, RemoteHostPlatform,
};

const MAX_PLUGIN_APPROVALS_BYTES: u64 = 256 * 1024;
const EVENT_CHANGED: &str = "unisync://changed";
const AUTO_SYNC_APPLY_TIMEOUT: Duration = Duration::from_secs(5);

/// Returns the compile-time desktop host platform for remote-control diagnostics.
pub(crate) fn current_host_platform() -> RemoteHostPlatform {
    #[cfg(target_os = "macos")]
    {
        RemoteHostPlatform::Macos
    }
    #[cfg(windows)]
    {
        RemoteHostPlatform::Windows
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        RemoteHostPlatform::Linux
    }
}

/// Pure, cross-platform testable helper detecting the active display session.
///
/// - macOS and Windows always report [`RemoteDisplaySession::Native`].
/// - Linux prefers `XDG_SESSION_TYPE` (`wayland` / `x11`), falling back to `WAYLAND_DISPLAY`
///   before `DISPLAY` (so Wayland sessions with XWayland `DISPLAY` set still report `Wayland`),
///   and [`RemoteDisplaySession::Unknown`] when no session indicator is present.
pub(crate) fn detect_display_session(
    is_linux: bool,
    xdg_session_type: Option<&str>,
    wayland_display: Option<&str>,
    display: Option<&str>,
) -> RemoteDisplaySession {
    if !is_linux {
        return RemoteDisplaySession::Native;
    }
    if let Some(session) = xdg_session_type.map(str::trim).filter(|s| !s.is_empty()) {
        if session.eq_ignore_ascii_case("wayland") {
            return RemoteDisplaySession::Wayland;
        }
        if session.eq_ignore_ascii_case("x11") {
            return RemoteDisplaySession::X11;
        }
    }
    if wayland_display.is_some_and(|v| !v.trim().is_empty()) {
        return RemoteDisplaySession::Wayland;
    }
    if display.is_some_and(|v| !v.trim().is_empty()) {
        return RemoteDisplaySession::X11;
    }
    RemoteDisplaySession::Unknown
}

/// Detects the display session of the running desktop host.
pub(crate) fn current_display_session() -> RemoteDisplaySession {
    let is_linux = current_host_platform() == RemoteHostPlatform::Linux;
    if !is_linux {
        return detect_display_session(false, None, None, None);
    }
    let xdg = std::env::var("XDG_SESSION_TYPE").ok();
    let wayland = std::env::var("WAYLAND_DISPLAY").ok();
    let display = std::env::var("DISPLAY").ok();
    detect_display_session(true, xdg.as_deref(), wayland.as_deref(), display.as_deref())
}

#[derive(Deserialize)]
struct PluginApprovalsSummary {
    #[serde(default)]
    approved_versions: HashMap<String, String>,
}

/// Bounded, non-engine check returning whether at least one external script plugin approval is
/// recorded in `plugin_approvals.json`. Never reads plugin scripts and never exposes paths or IDs.
pub(crate) fn read_plugin_approval_indicator(approvals_path: &Path) -> Option<bool> {
    let meta = match std::fs::symlink_metadata(approvals_path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Some(false),
        Err(_) => return None,
    };
    if meta.file_type().is_symlink()
        || !meta.is_file()
        || meta.len() > MAX_PLUGIN_APPROVALS_BYTES
    {
        return None;
    }
    let file = File::open(approvals_path).ok()?;
    let mut bytes = Vec::with_capacity(meta.len().min(MAX_PLUGIN_APPROVALS_BYTES) as usize);
    file.take(MAX_PLUGIN_APPROVALS_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_PLUGIN_APPROVALS_BYTES {
        return None;
    }
    let parsed: PluginApprovalsSummary = serde_json::from_slice(&bytes).ok()?;
    Some(!parsed.approved_versions.is_empty())
}

/// Tracks the actual OS-applied registration state for settings advertised in remote host
/// snapshots so snapshots never overstate unapplied configuration when startup registration
/// or rollback fails.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EffectiveOsSettings {
    /// Confirmed OS launch-at-login registration state, or `None` when probing or rollback failed.
    pub(crate) launch_at_login: Option<bool>,
    /// Active hotkey preset ONLY when every configured shortcut registered cleanly with the OS,
    /// or `None` when startup registration partially/completely failed or rollback failed.
    pub(crate) hotkey_preset: Option<HotkeyPresetId>,
}

impl EffectiveOsSettings {
    pub(crate) fn new(
        launch_at_login: Option<bool>,
        hotkey_preset: Option<HotkeyPresetId>,
    ) -> Self {
        Self {
            launch_at_login,
            hotkey_preset,
        }
    }
}

/// Evaluates a hotkey registration attempt on the current platform and returns
/// `(any_registered, effective_hotkey_preset)`.
///
/// A preset is reported as effectively active (`Some(prefs.preset)`) ONLY when registration
/// succeeded with zero failed bindings, every configured binding registered cleanly, AND the
/// configured shortcuts match the canonical bindings of `prefs.preset` (customized bindings
/// never advertise a canonical preset ID).
pub(crate) fn evaluate_hotkey_registration(
    prefs: &HotkeyPrefs,
    result: &Result<HotkeyRegistrationReport, String>,
) -> (bool, Option<HotkeyPresetId>) {
    evaluate_hotkey_registration_for_platform(prefs, TargetPlatform::current(), result)
}

/// Platform-parameterized variant of [`evaluate_hotkey_registration`] for cross-OS host
/// evaluation and unit testing.
pub(crate) fn evaluate_hotkey_registration_for_platform(
    prefs: &HotkeyPrefs,
    platform: TargetPlatform,
    result: &Result<HotkeyRegistrationReport, String>,
) -> (bool, Option<HotkeyPresetId>) {
    match result {
        Ok(report) => {
            let any_registered = report.any_registered();
            let expected = prefs.bindings().len();
            let all_ok =
                report.failed.is_empty() && report.registered.len() == expected && expected > 0;
            let matches_canonical =
                all_ok && hotkeys::matches_canonical_preset_bindings(prefs, prefs.preset, platform);
            (any_registered, matches_canonical.then_some(prefs.preset))
        }
        Err(_) => (false, None),
    }
}

/// Monotonic sequence ticket issued by [`AutoSyncCoordinator`] to prevent stale or timed-out
/// watcher updates from overwriting newer automatic-clipboard-sync transitions.
#[derive(Debug, Clone)]
pub(crate) struct AutoSyncTicket {
    pub(crate) seq: u64,
    pub(crate) desired: bool,
    pub(crate) cancelled: Arc<AtomicBool>,
}

impl AutoSyncTicket {
    pub(crate) fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

/// Sequence-tracked request passed from [`AutoSyncCoordinator`] into [`AutoSyncApplier`] and the
/// FIFO auto-sync worker thread.
#[derive(Debug, Clone)]
pub(crate) struct AutoSyncApplyRequest {
    pub(crate) ticket_seq: u64,
    pub(crate) desired: bool,
    pub(crate) cancelled: Arc<AtomicBool>,
    pub(crate) latest_seq: Arc<AtomicU64>,
    pub(crate) committed_desired: Arc<AtomicBool>,
}

/// Explicit failure reasons returned by [`AutoSyncCoordinator`] and [`transition_auto_sync`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AutoSyncError {
    ShuttingDown,
    StaleSequence {
        requested_seq: u64,
        latest_seq: u64,
        effective_enabled: Option<bool>,
    },
    ChannelClosed,
    WorkerFailed(String),
    ApplyFailed(String),
    PersistFailed(String),
}

impl fmt::Display for AutoSyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ShuttingDown => write!(f, "Desktop host is shutting down."),
            Self::StaleSequence {
                requested_seq,
                latest_seq,
                ..
            } => write!(
                f,
                "Stale automatic clipboard sync update (seq {requested_seq} superseded by {latest_seq})."
            ),
            Self::ChannelClosed => write!(f, "Clipboard auto-sync worker channel is closed."),
            Self::WorkerFailed(reason) => write!(f, "Clipboard auto-sync worker failed: {reason}"),
            Self::ApplyFailed(reason) => {
                write!(f, "Failed updating clipboard watcher state: {reason}")
            }
            Self::PersistFailed(reason) => {
                write!(f, "Failed persisting desktop preferences: {reason}")
            }
        }
    }
}

/// Pluggable platform clipboard watcher executor used by [`AutoSyncCoordinator`].
pub(crate) trait AutoSyncApplier: Send + Sync {
    fn apply_watcher(&self, req: &AutoSyncApplyRequest) -> Result<bool, AutoSyncError>;
    fn shutdown(&self) {}
}

/// Message processed in FIFO order by the desktop auto-sync worker thread.
pub(crate) enum AutoSyncWorkerMsg {
    Apply {
        ticket_seq: u64,
        desired: bool,
        cancelled: Arc<AtomicBool>,
        latest_seq: Arc<AtomicU64>,
        committed_desired: Arc<AtomicBool>,
        reply: std::sync::mpsc::SyncSender<Result<bool, AutoSyncError>>,
    },
    Shutdown,
}

/// Executes the ordered clipboard auto-sync worker loop used in production and deterministic
/// regression tests.
///
/// Guarantees:
/// - Skips tickets that were cancelled (e.g. caller timed out) or superseded (`ticket_seq < latest_seq`)
///   BEFORE touching the clipboard watcher.
/// - If a ticket is cancelled, superseded, or loses its reply receiver WHILE `apply_fn` is
///   executing, immediately reconciles the watcher back to `committed_desired` so a timed-out
///   enable can never leave the clipboard watcher silently active.
pub(crate) fn run_auto_sync_worker<F>(
    rx: std::sync::mpsc::Receiver<AutoSyncWorkerMsg>,
    shutting_down: Arc<AtomicBool>,
    mut apply_fn: F,
) where
    F: FnMut(bool) -> Result<bool, AutoSyncError>,
{
    while let Ok(msg) = rx.recv() {
        match msg {
            AutoSyncWorkerMsg::Shutdown => break,
            AutoSyncWorkerMsg::Apply {
                ticket_seq,
                desired,
                cancelled,
                latest_seq,
                committed_desired,
                reply,
            } => {
                if shutting_down.load(Ordering::Acquire) {
                    let _ = reply.send(Err(AutoSyncError::ShuttingDown));
                    break;
                }
                let current_latest = latest_seq.load(Ordering::Acquire);
                if cancelled.load(Ordering::Acquire) || ticket_seq < current_latest {
                    let _ = reply.send(Err(AutoSyncError::StaleSequence {
                        requested_seq: ticket_seq,
                        latest_seq: current_latest.max(ticket_seq),
                        effective_enabled: None,
                    }));
                    continue;
                }

                let result = apply_fn(desired);

                if shutting_down.load(Ordering::Acquire) {
                    let _ = reply.send(Err(AutoSyncError::ShuttingDown));
                    break;
                }

                let post_latest = latest_seq.load(Ordering::Acquire);
                let stale = ticket_seq < post_latest || cancelled.load(Ordering::Acquire);
                let applied = result.as_ref().ok().copied();
                // A rendezvous succeeds only if the caller actually received the result.
                // A timeout can race the send even after the cancellation check above.
                if !stale && reply.send(result).is_ok() {
                    continue;
                }
                let target = committed_desired.load(Ordering::Acquire);
                if applied.is_some_and(|value| value != target)
                    && !shutting_down.load(Ordering::Acquire)
                    && !matches!(apply_fn(target), Ok(actual) if actual == target)
                {
                    warn!("failed to restore clipboard watcher after an abandoned update");
                }
                if stale {
                    let _ = reply.send(Err(AutoSyncError::StaleSequence {
                        requested_seq: ticket_seq,
                        latest_seq: post_latest.max(ticket_seq),
                        effective_enabled: None,
                    }));
                }
            }
        }
    }
}

/// Production [`AutoSyncApplier`] backed by a dedicated ordered worker channel.
///
/// Holds ONLY the channel sender and shutdown flag (zero `AppState` or `UniSyncEngine` refs)
/// and propagates every send, worker-disconnect, timeout, and watcher apply failure explicitly.
pub(crate) struct ChannelAutoSyncApplier {
    tx: Mutex<Option<std::sync::mpsc::Sender<AutoSyncWorkerMsg>>>,
    shutting_down: Arc<AtomicBool>,
    timeout: Duration,
}

impl ChannelAutoSyncApplier {
    pub(crate) fn new(
        tx: std::sync::mpsc::Sender<AutoSyncWorkerMsg>,
        shutting_down: Arc<AtomicBool>,
    ) -> Self {
        Self::with_timeout(tx, shutting_down, AUTO_SYNC_APPLY_TIMEOUT)
    }

    pub(crate) fn with_timeout(
        tx: std::sync::mpsc::Sender<AutoSyncWorkerMsg>,
        shutting_down: Arc<AtomicBool>,
        timeout: Duration,
    ) -> Self {
        Self {
            tx: Mutex::new(Some(tx)),
            shutting_down,
            timeout,
        }
    }
}

impl AutoSyncApplier for ChannelAutoSyncApplier {
    fn apply_watcher(&self, req: &AutoSyncApplyRequest) -> Result<bool, AutoSyncError> {
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(AutoSyncError::ShuttingDown);
        }
        // No buffering: a late send must fail so the worker restores the last commit.
        let (reply_tx, reply_rx) = std::sync::mpsc::sync_channel(0);
        {
            let guard = lock_unpoisoned(&self.tx);
            let Some(tx) = guard.as_ref() else {
                return Err(if self.shutting_down.load(Ordering::Acquire) {
                    AutoSyncError::ShuttingDown
                } else {
                    AutoSyncError::ChannelClosed
                });
            };
            tx.send(AutoSyncWorkerMsg::Apply {
                ticket_seq: req.ticket_seq,
                desired: req.desired,
                cancelled: Arc::clone(&req.cancelled),
                latest_seq: Arc::clone(&req.latest_seq),
                committed_desired: Arc::clone(&req.committed_desired),
                reply: reply_tx,
            })
            .map_err(|_| {
                if self.shutting_down.load(Ordering::Acquire) {
                    AutoSyncError::ShuttingDown
                } else {
                    AutoSyncError::ChannelClosed
                }
            })?;
        }
        match reply_rx.recv_timeout(self.timeout) {
            Ok(result) => result,
            Err(err) => {
                req.cancelled.store(true, Ordering::Release);
                if self.shutting_down.load(Ordering::Acquire) {
                    return Err(AutoSyncError::ShuttingDown);
                }
                let message = match err {
                    std::sync::mpsc::RecvTimeoutError::Disconnected => {
                        "clipboard auto-sync worker exited unexpectedly"
                    }
                    std::sync::mpsc::RecvTimeoutError::Timeout => {
                        "clipboard auto-sync update timed out"
                    }
                };
                Err(AutoSyncError::WorkerFailed(message.into()))
            }
        }
    }

    fn shutdown(&self) {
        let tx = lock_unpoisoned(&self.tx).take();
        if let Some(tx) = tx {
            let _ = tx.send(AutoSyncWorkerMsg::Shutdown);
        }
    }
}

struct AutoSyncCoordinatorState {
    latest_issued_seq: u64,
    last_applied_seq: u64,
    effective_enabled: Option<bool>,
}

/// Single ordered coordinator governing ALL local and remote automatic-clipboard-sync watcher
/// state transitions.
///
/// Guarantees:
/// - Every transition receives a strictly monotonic sequence number.
/// - Stale, cancelled, or superseded tickets are rejected without mutating the clipboard watcher.
/// - Timeout or lost ack immediately invalidates cached `effective_enabled` to `None` so
///   subsequent transitions never early-return from stale cache and always reconcile explicitly.
/// - Channel-send, worker, timeout, and watcher errors are never ignored.
/// - Callers only observe `Ok(desired)` after the effective watcher state matches `desired`.
pub(crate) struct AutoSyncCoordinator {
    shutting_down: Arc<AtomicBool>,
    state: Mutex<AutoSyncCoordinatorState>,
    latest_seq: Arc<AtomicU64>,
    committed_desired: Arc<AtomicBool>,
    apply_lock: Mutex<()>,
    applier: Arc<dyn AutoSyncApplier>,
}

impl AutoSyncCoordinator {
    pub(crate) fn new(
        initial_effective: Option<bool>,
        shutting_down: Arc<AtomicBool>,
        applier: Arc<dyn AutoSyncApplier>,
    ) -> Self {
        Self {
            shutting_down,
            state: Mutex::new(AutoSyncCoordinatorState {
                latest_issued_seq: 0,
                last_applied_seq: 0,
                effective_enabled: initial_effective,
            }),
            latest_seq: Arc::new(AtomicU64::new(0)),
            committed_desired: Arc::new(AtomicBool::new(initial_effective.unwrap_or(false))),
            apply_lock: Mutex::new(()),
            applier,
        }
    }

    pub(crate) fn is_shutting_down(&self) -> bool {
        self.shutting_down.load(Ordering::Acquire)
    }

    pub(crate) fn effective_enabled(&self) -> Option<bool> {
        lock_unpoisoned(&self.state).effective_enabled
    }

    pub(crate) fn mark_effective_unknown(&self) {
        lock_unpoisoned(&self.state).effective_enabled = None;
    }

    pub(crate) fn set_committed_desired(&self, desired: bool) {
        self.committed_desired.store(desired, Ordering::Release);
    }

    pub(crate) fn shutdown(&self) {
        self.applier.shutdown();
    }

    pub(crate) fn issue_ticket(&self, desired: bool) -> Result<AutoSyncTicket, AutoSyncError> {
        if self.is_shutting_down() {
            return Err(AutoSyncError::ShuttingDown);
        }
        let mut st = lock_unpoisoned(&self.state);
        st.latest_issued_seq = st.latest_issued_seq.saturating_add(1);
        let seq = st.latest_issued_seq;
        self.latest_seq.store(seq, Ordering::Release);
        Ok(AutoSyncTicket {
            seq,
            desired,
            cancelled: Arc::new(AtomicBool::new(false)),
        })
    }

    pub(crate) fn apply_ticket(&self, ticket: AutoSyncTicket) -> Result<bool, AutoSyncError> {
        if self.is_shutting_down() {
            ticket.cancel();
            return Err(AutoSyncError::ShuttingDown);
        }
        let _exec = lock_unpoisoned(&self.apply_lock);
        if self.is_shutting_down() {
            ticket.cancel();
            return Err(AutoSyncError::ShuttingDown);
        }
        {
            let st = lock_unpoisoned(&self.state);
            if ticket.seq <= st.last_applied_seq || ticket.seq < st.latest_issued_seq {
                ticket.cancel();
                return Err(AutoSyncError::StaleSequence {
                    requested_seq: ticket.seq,
                    latest_seq: st.latest_issued_seq.max(st.last_applied_seq),
                    effective_enabled: st.effective_enabled,
                });
            }
        }

        let req = AutoSyncApplyRequest {
            ticket_seq: ticket.seq,
            desired: ticket.desired,
            cancelled: Arc::clone(&ticket.cancelled),
            latest_seq: Arc::clone(&self.latest_seq),
            committed_desired: Arc::clone(&self.committed_desired),
        };
        let applied = match self.applier.apply_watcher(&req) {
            Ok(applied) => applied,
            Err(err) => {
                if matches!(
                    err,
                    AutoSyncError::WorkerFailed(_) | AutoSyncError::ShuttingDown
                ) {
                    ticket.cancel();
                    lock_unpoisoned(&self.state).effective_enabled = None;
                }
                return Err(err);
            }
        };
        if applied != ticket.desired {
            lock_unpoisoned(&self.state).effective_enabled = Some(applied);
            return Err(AutoSyncError::ApplyFailed(format!(
                "watcher reported {applied} after requesting {}",
                ticket.desired
            )));
        }

        let mut st = lock_unpoisoned(&self.state);
        st.last_applied_seq = ticket.seq;
        st.effective_enabled = Some(applied);
        if st.latest_issued_seq > ticket.seq {
            return Err(AutoSyncError::StaleSequence {
                requested_seq: ticket.seq,
                latest_seq: st.latest_issued_seq,
                effective_enabled: st.effective_enabled,
            });
        }
        Ok(applied)
    }
}

/// Atomically updates automatic clipboard sync across BOTH local UI/tray and remote host paths.
///
/// Serializes under `prefs_writer`, applies the watcher state synchronously through
/// [`AutoSyncCoordinator`] BEFORE committing preferences, rolls back the watcher if disk
/// persistence fails (marking effective state unavailable if rollback fails), and never commits
/// stale in-memory state on error.
pub(crate) fn transition_auto_sync(
    prefs: &Arc<RwLock<DesktopPrefs>>,
    prefs_writer: &Arc<Mutex<()>>,
    data_dir: &Path,
    coordinator: &AutoSyncCoordinator,
    desired: bool,
) -> Result<bool, AutoSyncError> {
    if coordinator.is_shutting_down() {
        return Err(AutoSyncError::ShuttingDown);
    }

    let _writer = lock_unpoisoned(prefs_writer);
    if coordinator.is_shutting_down() {
        return Err(AutoSyncError::ShuttingDown);
    }

    let prev_prefs = read_unpoisoned(prefs).clone();
    let prev_enabled = prev_prefs.automatic_clipboard_sync;
    let prev_effective = coordinator.effective_enabled();

    if prev_enabled == desired && prev_effective == Some(desired) {
        coordinator.set_committed_desired(desired);
        return Ok(desired);
    }

    coordinator.set_committed_desired(prev_enabled);
    let ticket = coordinator.issue_ticket(desired)?;
    let actual = coordinator.apply_ticket(ticket)?;
    if actual != desired {
        return Err(AutoSyncError::ApplyFailed(
            "clipboard watcher did not converge to requested state".into(),
        ));
    }

    if coordinator.is_shutting_down() {
        coordinator.mark_effective_unknown();
        return Err(AutoSyncError::ShuttingDown);
    }

    let mut next_prefs = prev_prefs;
    next_prefs.automatic_clipboard_sync = desired;

    if let Err(err) = write_desktop_prefs_to_dir(data_dir, &next_prefs) {
        // A previous timeout invalidates the live cache, but the last committed
        // setting is still known. Never leave a failed enable running in that case.
        if desired != prev_enabled {
            let restored = coordinator
                .issue_ticket(prev_enabled)
                .and_then(|ticket| coordinator.apply_ticket(ticket))
                .is_ok_and(|applied| applied == prev_enabled);
            if !restored {
                coordinator.mark_effective_unknown();
                return Err(AutoSyncError::PersistFailed(format!(
                    "{err}. Could not restore clipboard watcher state."
                )));
            }
        }
        return Err(AutoSyncError::PersistFailed(err));
    }

    *write_unpoisoned(prefs) = next_prefs;
    coordinator.set_committed_desired(desired);
    Ok(desired)
}

/// Injectable OS/UI backend for [`DesktopRemoteHostAdapter`].
///
/// Implementations must remain strictly bounded and MUST NOT call back into `UniSyncEngine`.
pub(crate) trait RemoteHostBackend: Send + Sync {
    fn display_session(&self) -> RemoteDisplaySession;
    fn hotkey_target_platform(&self) -> TargetPlatform;
    fn os_autostart(&self) -> Option<bool>;
    fn apply_os_autostart(&self, enabled: bool) -> Result<(), String>;
    fn register_hotkeys(&self, prefs: &HotkeyPrefs) -> Result<HotkeyRegistrationReport, String>;
    fn request_tray_refresh(&self);
    fn os_accessibility_status(&self) -> Option<bool>;
    fn os_permissions_status(&self) -> Option<bool>;
    fn mcp_running(&self) -> bool;
    fn script_plugin_approved(&self) -> Option<bool>;
    fn emit_settings_changed(&self, change: &'static str);
    fn emit_remote_activity(&self, _activity: &RemoteHostActivity) {}
}

/// Live Tauri desktop host backend holding ONLY non-engine handles.
pub(crate) struct TauriRemoteHostBackend {
    app: AppHandle,
    approvals_path: PathBuf,
    mcp_running: Arc<AtomicBool>,
    shutting_down: Arc<AtomicBool>,
    tray_refresh_notify: Arc<tokio::sync::Notify>,
}

impl TauriRemoteHostBackend {
    pub(crate) fn new(
        app: AppHandle,
        data_dir: &Path,
        mcp_running: Arc<AtomicBool>,
        shutting_down: Arc<AtomicBool>,
        tray_refresh_notify: Arc<tokio::sync::Notify>,
    ) -> Self {
        Self {
            app,
            approvals_path: data_dir.join("plugin_approvals.json"),
            mcp_running,
            shutting_down,
            tray_refresh_notify,
        }
    }
}

impl RemoteHostBackend for TauriRemoteHostBackend {
    fn display_session(&self) -> RemoteDisplaySession {
        current_display_session()
    }

    fn hotkey_target_platform(&self) -> TargetPlatform {
        TargetPlatform::current()
    }

    fn os_autostart(&self) -> Option<bool> {
        crate::detect_os_autostart_enabled()
    }

    fn apply_os_autostart(&self, enabled: bool) -> Result<(), String> {
        if self.shutting_down.load(Ordering::Acquire) {
            return Err("Desktop host is shutting down.".into());
        }
        crate::apply_os_autostart(enabled)
    }

    fn register_hotkeys(&self, prefs: &HotkeyPrefs) -> Result<HotkeyRegistrationReport, String> {
        if self.shutting_down.load(Ordering::Acquire) {
            return Err("Desktop host is shutting down.".into());
        }
        hotkeys::register_hotkey_prefs_with_shutdown(
            &self.app,
            prefs,
            &self.shutting_down,
            crate::handle_hotkey_action,
        )
    }

    fn request_tray_refresh(&self) {
        if self.shutting_down.load(Ordering::Acquire) {
            return;
        }
        // Wake the async tray refresh task without blocking on Tauri's main thread or touching
        // `UniSyncEngine` while `remote_control.host` is held.
        self.tray_refresh_notify.notify_one();
    }

    fn os_accessibility_status(&self) -> Option<bool> {
        #[cfg(target_os = "macos")]
        {
            Some(unisync_platform_macos::is_accessibility_trusted(false))
        }
        #[cfg(not(target_os = "macos"))]
        {
            None
        }
    }

    fn os_permissions_status(&self) -> Option<bool> {
        #[cfg(target_os = "macos")]
        {
            Some(unisync_platform_macos::is_accessibility_trusted(false))
        }
        #[cfg(not(target_os = "macos"))]
        {
            None
        }
    }

    fn mcp_running(&self) -> bool {
        self.mcp_running.load(Ordering::Acquire)
    }

    fn script_plugin_approved(&self) -> Option<bool> {
        read_plugin_approval_indicator(&self.approvals_path)
    }

    fn emit_settings_changed(&self, change: &'static str) {
        if self.shutting_down.load(Ordering::Acquire) {
            return;
        }
        let _ = self.app.emit(
            EVENT_REMOTE_SETTINGS_CHANGED,
            RemoteSettingsChangedEventDto {
                change: change.to_string(),
                controller_name: None,
            },
        );
        let _ = self.app.emit(EVENT_CHANGED, ());
    }

    fn emit_remote_activity(&self, activity: &RemoteHostActivity) {
        if !self.shutting_down.load(Ordering::Acquire) {
            let _ = self.app.emit(EVENT_REMOTE_SETTINGS_CHANGED, RemoteSettingsChangedEventDto {
                change: activity.setting.clone(),
                controller_name: Some(activity.controller_name.clone()),
            });
        }
    }
}

/// Desktop implementation of [`RemoteHostControlDelegate`].
///
/// Structurally holds ZERO `UniSyncEngine` or `AppState` references.
pub(crate) struct DesktopRemoteHostAdapter<B: RemoteHostBackend> {
    prefs: Arc<RwLock<DesktopPrefs>>,
    prefs_writer: Arc<Mutex<()>>,
    data_dir: PathBuf,
    hotkey_registered: Arc<AtomicBool>,
    effective_os: Arc<Mutex<EffectiveOsSettings>>,
    auto_sync: Arc<AutoSyncCoordinator>,
    shutting_down: Arc<AtomicBool>,
    backend: B,
}

impl<B: RemoteHostBackend> DesktopRemoteHostAdapter<B> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        prefs: Arc<RwLock<DesktopPrefs>>,
        prefs_writer: Arc<Mutex<()>>,
        data_dir: PathBuf,
        hotkey_registered: Arc<AtomicBool>,
        effective_os: Arc<Mutex<EffectiveOsSettings>>,
        auto_sync: Arc<AutoSyncCoordinator>,
        shutting_down: Arc<AtomicBool>,
        backend: B,
    ) -> Self {
        Self {
            prefs,
            prefs_writer,
            data_dir,
            hotkey_registered,
            effective_os,
            auto_sync,
            shutting_down,
            backend,
        }
    }

    fn is_shutting_down(&self) -> bool {
        self.shutting_down.load(Ordering::Acquire)
    }

    fn apply_startup(&self, enabled: bool) -> Result<(), RemoteHostError> {
        if self.is_shutting_down() {
            return Err(RemoteHostError::UnsupportedOnPlatform);
        }

        let _writer = lock_unpoisoned(&self.prefs_writer);
        if self.is_shutting_down() {
            return Err(RemoteHostError::UnsupportedOnPlatform);
        }

        let prev_prefs = read_unpoisoned(&self.prefs).clone();
        let prev_autostart = prev_prefs.autostart;
        // Login items may have changed outside the app since launch.
        let prev_effective = self.backend.os_autostart();

        if self.backend.apply_os_autostart(enabled).is_err() {
            if self.is_shutting_down() {
                return Err(RemoteHostError::UnsupportedOnPlatform);
            }
            warn!("remote host declined startup change: OS autostart update failed");
            return Err(RemoteHostError::Declined);
        }

        if self.is_shutting_down() {
            lock_unpoisoned(&self.effective_os).launch_at_login = None;
            return Err(RemoteHostError::UnsupportedOnPlatform);
        }

        let mut next_prefs = prev_prefs;
        next_prefs.autostart = enabled;

        if self.backend.os_autostart() != Some(enabled)
            || write_desktop_prefs_to_dir(&self.data_dir, &next_prefs).is_err()
        {
            warn!("remote host could not verify or persist startup change");
            let rollback_target = prev_effective.unwrap_or(prev_autostart);
            if rollback_target != enabled {
                if self.is_shutting_down() {
                    lock_unpoisoned(&self.effective_os).launch_at_login = None;
                    return Err(RemoteHostError::UnsupportedOnPlatform);
                }
                if self.backend.apply_os_autostart(rollback_target).is_ok()
                    && self.backend.os_autostart() == Some(rollback_target)
                {
                    lock_unpoisoned(&self.effective_os).launch_at_login = Some(rollback_target);
                } else {
                    warn!("remote host startup rollback failed; marking effective startup unavailable");
                    lock_unpoisoned(&self.effective_os).launch_at_login = None;
                }
            } else {
                lock_unpoisoned(&self.effective_os).launch_at_login = self.backend.os_autostart();
            }
            return Err(RemoteHostError::Declined);
        }

        *write_unpoisoned(&self.prefs) = next_prefs;
        lock_unpoisoned(&self.effective_os).launch_at_login = Some(enabled);
        drop(_writer);

        if !self.is_shutting_down() {
            self.backend.emit_settings_changed("startup");
        }
        Ok(())
    }

    fn apply_hotkey_preset(&self, preset_name: &str) -> Result<(), RemoteHostError> {
        if self.is_shutting_down() {
            return Err(RemoteHostError::UnsupportedOnPlatform);
        }

        let available = HotkeyPresetId::available_ids();
        if !available.iter().any(|id| id == preset_name) {
            return Err(RemoteHostError::Declined);
        }
        let Some(preset_id) = HotkeyPresetId::parse_id(preset_name) else {
            return Err(RemoteHostError::Declined);
        };

        let _writer = lock_unpoisoned(&self.prefs_writer);
        if self.is_shutting_down() {
            return Err(RemoteHostError::UnsupportedOnPlatform);
        }

        let platform = self.backend.hotkey_target_platform();
        let prev_prefs = read_unpoisoned(&self.prefs).clone();
        let prev_hotkeys = prev_prefs.effective_hotkeys();

        let mut next_hotkeys = HotkeyPrefs::for_preset(preset_id, platform);
        next_hotkeys.main_window = prev_hotkeys.main_window.clone();
        next_hotkeys.bare_digits_fast_paste = prev_hotkeys.bare_digits_fast_paste;
        next_hotkeys.experimental_auto_pop = prev_hotkeys.experimental_auto_pop;

        if hotkeys::validate_hotkey_prefs_for_platform(&next_hotkeys, platform).is_err() {
            warn!(
                preset = preset_id.as_str(),
                "remote host declined hotkey preset: shortcut validation failed"
            );
            return Err(RemoteHostError::Declined);
        }

        if self.is_shutting_down() {
            return Err(RemoteHostError::UnsupportedOnPlatform);
        }

        let reg_result = self.backend.register_hotkeys(&next_hotkeys);
        if self.is_shutting_down() {
            // Never dispatch a blocking rollback call during teardown.
            lock_unpoisoned(&self.effective_os).hotkey_preset = None;
            return Err(RemoteHostError::UnsupportedOnPlatform);
        }

        let (any_registered, effective_preset) =
            evaluate_hotkey_registration_for_platform(&next_hotkeys, platform, &reg_result);
        if effective_preset != Some(preset_id) {
            let rb_result = self.backend.register_hotkeys(&prev_hotkeys);
            let (rb_any, rb_preset) =
                evaluate_hotkey_registration_for_platform(&prev_hotkeys, platform, &rb_result);
            self.hotkey_registered.store(rb_any, Ordering::Relaxed);
            lock_unpoisoned(&self.effective_os).hotkey_preset = rb_preset;
            warn!(
                preset = preset_id.as_str(),
                rollback_effective = ?rb_preset,
                "remote host declined hotkey preset: global shortcut registration failed"
            );
            return Err(if self.is_shutting_down() {
                RemoteHostError::UnsupportedOnPlatform
            } else {
                RemoteHostError::Declined
            });
        }

        let mut next_prefs = prev_prefs;
        next_prefs.hotkey = next_hotkeys.legacy_hotkey();
        next_prefs.hotkeys = Some(next_hotkeys);

        if write_desktop_prefs_to_dir(&self.data_dir, &next_prefs).is_err() {
            if self.is_shutting_down() {
                lock_unpoisoned(&self.effective_os).hotkey_preset = None;
                return Err(RemoteHostError::UnsupportedOnPlatform);
            }
            let rb_result = self.backend.register_hotkeys(&prev_hotkeys);
            let (rb_any, rb_preset) =
                evaluate_hotkey_registration_for_platform(&prev_hotkeys, platform, &rb_result);
            self.hotkey_registered.store(rb_any, Ordering::Relaxed);
            lock_unpoisoned(&self.effective_os).hotkey_preset = rb_preset;
            warn!(
                preset = preset_id.as_str(),
                rollback_effective = ?rb_preset,
                "remote host declined hotkey preset: persisting desktop preferences failed"
            );
            return Err(RemoteHostError::Declined);
        }

        *write_unpoisoned(&self.prefs) = next_prefs;
        self.hotkey_registered
            .store(any_registered, Ordering::Relaxed);
        lock_unpoisoned(&self.effective_os).hotkey_preset = effective_preset;
        drop(_writer);

        if !self.is_shutting_down() {
            self.backend.emit_settings_changed("hotkey_preset");
        }
        Ok(())
    }

    fn apply_auto_sync(&self, enabled: bool) -> Result<(), RemoteHostError> {
        if self.is_shutting_down() {
            return Err(RemoteHostError::UnsupportedOnPlatform);
        }

        match transition_auto_sync(
            &self.prefs,
            &self.prefs_writer,
            &self.data_dir,
            &self.auto_sync,
            enabled,
        ) {
            Ok(_) => {
                if !self.is_shutting_down() {
                    self.backend.request_tray_refresh();
                    self.backend.emit_settings_changed("auto_sync");
                }
                Ok(())
            }
            Err(AutoSyncError::ShuttingDown) => Err(RemoteHostError::UnsupportedOnPlatform),
            Err(err) => {
                warn!("remote host declined auto-sync change: {err}");
                Err(RemoteHostError::Declined)
            }
        }
    }
}

impl<B: RemoteHostBackend> RemoteHostControlDelegate for DesktopRemoteHostAdapter<B> {
    fn remote_change_recorded(&self, activity: &RemoteHostActivity) {
        self.backend.emit_remote_activity(activity);
    }

    fn settings(&self) -> RemoteHostSettings {
        if self.is_shutting_down() {
            return RemoteHostSettings::default();
        }
        let prefs = read_unpoisoned(&self.prefs).clone();
        let effective = lock_unpoisoned(&self.effective_os).clone();
        let effective_hotkeys = prefs.effective_hotkeys();
        let platform = self.backend.hotkey_target_platform();
        let mcp_enabled_or_running = prefs.mcp_enabled || self.backend.mcp_running();
        let quick_save_configured = prefs
            .download_dir
            .as_deref()
            .map(str::trim)
            .is_some_and(|path| !path.is_empty() && !native_security::is_unc_or_scheme_path(path));

        RemoteHostSettings {
            display_session: self.backend.display_session(),
            startup_enabled: self.backend.os_autostart(),
            hotkey_preset: effective
                .hotkey_preset
                .filter(|preset| {
                    hotkeys::matches_canonical_preset_bindings(
                        &effective_hotkeys,
                        *preset,
                        platform,
                    )
                })
                .map(|preset| preset.as_str().to_string()),
            available_hotkey_presets: HotkeyPresetId::available_ids(),
            auto_sync: self.auto_sync.effective_enabled(),
            local_only_statuses: vec![
                LocalOnlyStatus {
                    capability: LocalOnlyCapability::OsAccessibility,
                    enabled: self.backend.os_accessibility_status(),
                },
                LocalOnlyStatus {
                    capability: LocalOnlyCapability::McpServerAuth,
                    enabled: Some(mcp_enabled_or_running),
                },
                LocalOnlyStatus {
                    capability: LocalOnlyCapability::ScriptPluginApproval,
                    enabled: self.backend.script_plugin_approved(),
                },
                LocalOnlyStatus {
                    capability: LocalOnlyCapability::QuickSaveFolder,
                    enabled: Some(quick_save_configured),
                },
                LocalOnlyStatus {
                    capability: LocalOnlyCapability::BackupPassphrase,
                    // Backup passphrases are never persisted on disk (transient per export/import).
                    enabled: Some(false),
                },
                LocalOnlyStatus {
                    capability: LocalOnlyCapability::OsPermissions,
                    enabled: self.backend.os_permissions_status(),
                },
            ],
        }
    }

    fn apply(&self, change: RemoteHostChange) -> Result<(), RemoteHostError> {
        if self.is_shutting_down() {
            return Err(RemoteHostError::UnsupportedOnPlatform);
        }
        match change {
            RemoteHostChange::Startup(enabled) => self.apply_startup(enabled),
            RemoteHostChange::HotkeyPreset(preset_name) => self.apply_hotkey_preset(&preset_name),
            RemoteHostChange::AutoSync(enabled) => self.apply_auto_sync(enabled),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hotkeys::HotkeyAction;
    use std::collections::HashSet;
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};
    use std::sync::Barrier;
    use unisync_core::{CreateTeamCircleParams, EngineConfig, UniSyncEngine};
    use unisync_protocol::{
        PairingMode, PlatformKind, RemoteControlAction, RemoteControlResultStatus,
        RemoteControlScope, RemoteHostSnapshot,
    };

    #[derive(Clone)]
    struct MockBackendState {
        display_session: RemoteDisplaySession,
        target_platform: TargetPlatform,
        fail_autostart: bool,
        os_autostart: Option<bool>,
        ignore_autostart: bool,
        fail_autostart_values: Vec<bool>,
        fail_hotkey_preset: Option<HotkeyPresetId>,
        fail_hotkey_presets: Vec<HotkeyPresetId>,
        fail_hotkey_partial: bool,
        fail_auto_sync_watcher: bool,
        fail_auto_sync_values: Vec<bool>,
        current_watcher_auto_sync: bool,
        os_accessibility: Option<bool>,
        os_permissions: Option<bool>,
        mcp_running: bool,
        script_plugin_approved: Option<bool>,
        autostart_calls: Vec<bool>,
        registered_hotkeys: Vec<HotkeyPrefs>,
        auto_sync_calls: Vec<bool>,
        tray_refresh_calls: usize,
        emitted_events: Vec<&'static str>,
    }

    impl Default for MockBackendState {
        fn default() -> Self {
            Self {
                display_session: RemoteDisplaySession::Native,
                target_platform: TargetPlatform::current(),
                fail_autostart: false,
                os_autostart: Some(false),
                ignore_autostart: false,
                fail_autostart_values: Vec::new(),
                fail_hotkey_preset: None,
                fail_hotkey_presets: Vec::new(),
                fail_hotkey_partial: false,
                fail_auto_sync_watcher: false,
                fail_auto_sync_values: Vec::new(),
                current_watcher_auto_sync: true,
                os_accessibility: None,
                os_permissions: None,
                mcp_running: false,
                script_plugin_approved: Some(false),
                autostart_calls: Vec::new(),
                registered_hotkeys: Vec::new(),
                auto_sync_calls: Vec::new(),
                tray_refresh_calls: 0,
                emitted_events: Vec::new(),
            }
        }
    }

    #[derive(Clone, Default)]
    struct MockBackend {
        state: Arc<Mutex<MockBackendState>>,
    }

    impl AutoSyncApplier for MockBackend {
        fn apply_watcher(&self, req: &AutoSyncApplyRequest) -> Result<bool, AutoSyncError> {
            let enabled = req.desired;
            let mut st = lock_unpoisoned(&self.state);
            st.auto_sync_calls.push(enabled);
            if st.fail_auto_sync_watcher || st.fail_auto_sync_values.contains(&enabled) {
                return Err(AutoSyncError::ApplyFailed(
                    "simulated clipboard watcher apply failure".into(),
                ));
            }
            st.current_watcher_auto_sync = enabled;
            Ok(enabled)
        }
    }

    impl RemoteHostBackend for MockBackend {
        fn display_session(&self) -> RemoteDisplaySession {
            lock_unpoisoned(&self.state).display_session
        }

        fn hotkey_target_platform(&self) -> TargetPlatform {
            lock_unpoisoned(&self.state).target_platform
        }

        fn os_autostart(&self) -> Option<bool> {
            lock_unpoisoned(&self.state).os_autostart
        }

        fn apply_os_autostart(&self, enabled: bool) -> Result<(), String> {
            let mut st = lock_unpoisoned(&self.state);
            st.autostart_calls.push(enabled);
            if st.fail_autostart || st.fail_autostart_values.contains(&enabled) {
                st.os_autostart = None;
                Err("simulated autostart failure".into())
            } else {
                if !st.ignore_autostart {
                    st.os_autostart = Some(enabled);
                }
                Ok(())
            }
        }

        fn register_hotkeys(
            &self,
            prefs: &HotkeyPrefs,
        ) -> Result<HotkeyRegistrationReport, String> {
            let mut st = lock_unpoisoned(&self.state);
            st.registered_hotkeys.push(prefs.clone());
            if st.fail_hotkey_preset == Some(prefs.preset)
                || st.fail_hotkey_presets.contains(&prefs.preset)
            {
                if st.fail_hotkey_partial {
                    return Ok(HotkeyRegistrationReport {
                        registered: vec![HotkeyAction::CopiedStack],
                        failed: vec![(
                            HotkeyAction::QuickShelf,
                            "simulated OS shortcut conflict".into(),
                        )],
                    });
                }
                return Err("simulated shortcut registration failure".into());
            }
            Ok(HotkeyRegistrationReport {
                registered: prefs.bindings().into_iter().map(|(a, _)| a).collect(),
                failed: Vec::new(),
            })
        }

        fn request_tray_refresh(&self) {
            lock_unpoisoned(&self.state).tray_refresh_calls += 1;
        }

        fn os_accessibility_status(&self) -> Option<bool> {
            lock_unpoisoned(&self.state).os_accessibility
        }

        fn os_permissions_status(&self) -> Option<bool> {
            lock_unpoisoned(&self.state).os_permissions
        }

        fn mcp_running(&self) -> bool {
            lock_unpoisoned(&self.state).mcp_running
        }

        fn script_plugin_approved(&self) -> Option<bool> {
            lock_unpoisoned(&self.state).script_plugin_approved
        }

        fn emit_settings_changed(&self, change: &'static str) {
            lock_unpoisoned(&self.state).emitted_events.push(change);
        }
    }

    struct AdapterHarness {
        adapter: DesktopRemoteHostAdapter<MockBackend>,
        prefs: Arc<RwLock<DesktopPrefs>>,
        prefs_writer: Arc<Mutex<()>>,
        hotkey_registered: Arc<AtomicBool>,
        effective_os: Arc<Mutex<EffectiveOsSettings>>,
        auto_sync: Arc<AutoSyncCoordinator>,
        shutting_down: Arc<AtomicBool>,
    }

    fn make_adapter_harness(
        dir: &Path,
        prefs: DesktopPrefs,
        backend: MockBackend,
        initial_effective: EffectiveOsSettings,
    ) -> AdapterHarness {
        lock_unpoisoned(&backend.state).current_watcher_auto_sync = prefs.automatic_clipboard_sync;
        lock_unpoisoned(&backend.state).os_autostart = initial_effective.launch_at_login;
        let initial_auto_sync = Some(prefs.automatic_clipboard_sync);
        let prefs_arc = Arc::new(RwLock::new(prefs));
        let prefs_writer = Arc::new(Mutex::new(()));
        let hotkey_registered = Arc::new(AtomicBool::new(initial_effective.hotkey_preset.is_some()));
        let effective_os = Arc::new(Mutex::new(initial_effective));
        let shutting_down = Arc::new(AtomicBool::new(false));
        let auto_sync = Arc::new(AutoSyncCoordinator::new(
            initial_auto_sync,
            Arc::clone(&shutting_down),
            Arc::new(backend.clone()),
        ));
        let adapter = DesktopRemoteHostAdapter::new(
            Arc::clone(&prefs_arc),
            Arc::clone(&prefs_writer),
            dir.to_path_buf(),
            Arc::clone(&hotkey_registered),
            Arc::clone(&effective_os),
            Arc::clone(&auto_sync),
            Arc::clone(&shutting_down),
            backend,
        );
        AdapterHarness {
            adapter,
            prefs: prefs_arc,
            prefs_writer,
            hotkey_registered,
            effective_os,
            auto_sync,
            shutting_down,
        }
    }

    fn make_adapter(
        dir: &Path,
        prefs: DesktopPrefs,
        backend: MockBackend,
    ) -> (
        DesktopRemoteHostAdapter<MockBackend>,
        Arc<RwLock<DesktopPrefs>>,
        Arc<AtomicBool>,
    ) {
        let initial_effective =
            EffectiveOsSettings::new(Some(prefs.autostart), Some(prefs.effective_hotkeys().preset));
        let h = make_adapter_harness(dir, prefs, backend, initial_effective);
        (h.adapter, h.prefs, h.hotkey_registered)
    }

    fn read_persisted_prefs(dir: &Path) -> DesktopPrefs {
        let raw = std::fs::read_to_string(dir.join("desktop_prefs.json"))
            .expect("read desktop_prefs.json");
        serde_json::from_str(&raw).expect("parse desktop_prefs.json")
    }

    #[test]
    fn detect_display_session_covers_native_wayland_x11_and_unknown() {
        // macOS and Windows always report Native even if Linux env vars are set.
        assert_eq!(
            detect_display_session(false, Some("wayland"), Some("wayland-0"), Some(":0")),
            RemoteDisplaySession::Native
        );
        assert_eq!(
            detect_display_session(false, None, None, None),
            RemoteDisplaySession::Native
        );

        // Linux: XDG_SESSION_TYPE takes precedence (case-insensitive, trimmed).
        assert_eq!(
            detect_display_session(true, Some("wayland"), None, Some(":0")),
            RemoteDisplaySession::Wayland
        );
        assert_eq!(
            detect_display_session(true, Some(" WAYLAND "), None, Some(":0")),
            RemoteDisplaySession::Wayland
        );
        assert_eq!(
            detect_display_session(true, Some("x11"), Some("wayland-0"), Some(":0")),
            RemoteDisplaySession::X11
        );
        assert_eq!(
            detect_display_session(true, Some("X11"), None, None),
            RemoteDisplaySession::X11
        );

        // Linux fallback: WAYLAND_DISPLAY beats DISPLAY (XWayland sets both).
        assert_eq!(
            detect_display_session(true, None, Some("wayland-0"), Some(":0")),
            RemoteDisplaySession::Wayland
        );
        assert_eq!(
            detect_display_session(true, Some("tty"), Some("wayland-1"), Some(":0")),
            RemoteDisplaySession::Wayland
        );
        assert_eq!(
            detect_display_session(true, None, Some("  "), Some(":0")),
            RemoteDisplaySession::X11
        );
        assert_eq!(
            detect_display_session(true, Some(""), None, Some(":1")),
            RemoteDisplaySession::X11
        );
        assert_eq!(
            detect_display_session(true, None, None, None),
            RemoteDisplaySession::Unknown
        );
        assert_eq!(
            detect_display_session(true, Some("tty"), Some(""), Some("")),
            RemoteDisplaySession::Unknown
        );

        // Host platform matches compile target.
        let platform = current_host_platform();
        if cfg!(target_os = "macos") {
            assert_eq!(platform, RemoteHostPlatform::Macos);
            assert_eq!(current_display_session(), RemoteDisplaySession::Native);
        } else if cfg!(windows) {
            assert_eq!(platform, RemoteHostPlatform::Windows);
            assert_eq!(current_display_session(), RemoteDisplaySession::Native);
        } else {
            assert_eq!(platform, RemoteHostPlatform::Linux);
        }
    }

    #[test]
    fn startup_snapshot_tracks_external_changes_and_declines_unconfirmed_writes() {
        let dir = tempfile::tempdir().unwrap();
        let backend = MockBackend::default();
        let (adapter, prefs, _) = make_adapter(dir.path(), DesktopPrefs::default(), backend.clone());
        lock_unpoisoned(&backend.state).os_autostart = Some(true);
        assert_eq!(adapter.settings().startup_enabled, Some(true));
        lock_unpoisoned(&backend.state).os_autostart = None;
        assert_eq!(adapter.settings().startup_enabled, None);
        {
            let mut state = lock_unpoisoned(&backend.state);
            state.os_autostart = Some(false);
            state.ignore_autostart = true;
        }
        assert!(matches!(
            adapter.apply(RemoteHostChange::Startup(true)),
            Err(RemoteHostError::Declined)
        ));
        assert!(!read_unpoisoned(&prefs).autostart);
        assert!(!dir.path().join("desktop_prefs.json").exists());
        assert!(lock_unpoisoned(&backend.state).emitted_events.is_empty());
    }

    #[test]
    fn startup_toggle_persists_reports_and_declines_on_os_or_disk_failure() {
        let dir = tempfile::tempdir().unwrap();
        let backend = MockBackend::default();
        let (adapter, prefs_arc, _) = make_adapter(dir.path(), DesktopPrefs::default(), backend.clone());

        assert_eq!(adapter.settings().startup_enabled, Some(false));
        adapter.apply(RemoteHostChange::Startup(true)).unwrap();
        assert_eq!(adapter.settings().startup_enabled, Some(true));
        assert!(read_persisted_prefs(dir.path()).autostart);
        assert_eq!(lock_unpoisoned(&backend.state).autostart_calls, vec![true]);
        assert_eq!(
            lock_unpoisoned(&backend.state).emitted_events,
            vec!["startup"]
        );

        // Simulated OS failure must NOT mutate prefs or emit an event.
        lock_unpoisoned(&backend.state).fail_autostart = true;
        assert!(matches!(
            adapter.apply(RemoteHostChange::Startup(false)),
            Err(RemoteHostError::Declined)
        ));
        assert!(read_unpoisoned(&prefs_arc).autostart);
        assert!(read_persisted_prefs(dir.path()).autostart);
        assert_eq!(lock_unpoisoned(&backend.state).emitted_events.len(), 1);

        // Persistence failure rolls back OS autostart and preserves in-memory prefs.
        let bad_dir = dir.path().join("missing-subdir");
        let backend2 = MockBackend::default();
        let initial = DesktopPrefs {
            autostart: false,
            ..DesktopPrefs::default()
        };
        let (failing_adapter, prefs2, _) = make_adapter(&bad_dir, initial, backend2.clone());
        assert!(matches!(
            failing_adapter.apply(RemoteHostChange::Startup(true)),
            Err(RemoteHostError::Declined)
        ));
        assert!(!read_unpoisoned(&prefs2).autostart);
        assert_eq!(
            lock_unpoisoned(&backend2.state).autostart_calls,
            vec![true, false]
        );
        assert!(lock_unpoisoned(&backend2.state).emitted_events.is_empty());
    }

    #[test]
    fn hotkey_preset_switches_preserves_options_rolls_back_on_failure_and_rejects_invalid() {
        let dir = tempfile::tempdir().unwrap();
        let backend = MockBackend::default();
        lock_unpoisoned(&backend.state).target_platform = TargetPlatform::Windows;
        let mut initial_hotkeys = HotkeyPrefs::for_preset(HotkeyPresetId::Standard, TargetPlatform::Windows);
        initial_hotkeys.main_window = Some("Ctrl+Alt+Shift+U".into());
        initial_hotkeys.bare_digits_fast_paste = true;
        initial_hotkeys.experimental_auto_pop = true;
        let initial_prefs = DesktopPrefs {
            hotkey: initial_hotkeys.legacy_hotkey(),
            hotkeys: Some(initial_hotkeys),
            ..DesktopPrefs::default()
        };
        let (adapter, prefs_arc, hotkey_registered) =
            make_adapter(dir.path(), initial_prefs, backend.clone());

        assert_eq!(adapter.settings().hotkey_preset.as_deref(), Some("standard"));
        assert_eq!(
            adapter.settings().available_hotkey_presets,
            vec!["standard", "plain_text_purist", "stack_only"]
        );

        // Switch standard -> plain_text_purist
        adapter
            .apply(RemoteHostChange::HotkeyPreset("plain_text_purist".into()))
            .unwrap();
        assert_eq!(
            adapter.settings().hotkey_preset.as_deref(),
            Some("plain_text_purist")
        );
        let persisted = read_persisted_prefs(dir.path());
        let persisted_hk = persisted.effective_hotkeys();
        assert_eq!(persisted_hk.preset, HotkeyPresetId::PlainTextPurist);
        assert_eq!(persisted_hk.quick_shelf, "Alt+Shift+S");
        assert_eq!(
            persisted_hk.main_window.as_deref(),
            Some("Ctrl+Alt+Shift+U")
        );
        assert!(persisted_hk.bare_digits_fast_paste);
        assert!(persisted_hk.experimental_auto_pop);
        assert!(hotkey_registered.load(Ordering::Relaxed));

        // Switch plain_text_purist -> stack_only
        adapter
            .apply(RemoteHostChange::HotkeyPreset("stack_only".into()))
            .unwrap();
        assert_eq!(
            adapter.settings().hotkey_preset.as_deref(),
            Some("stack_only")
        );
        let persisted_stack = read_persisted_prefs(dir.path()).effective_hotkeys();
        assert_eq!(persisted_stack.preset, HotkeyPresetId::StackOnly);
        assert_eq!(persisted_stack.quick_shelf, "");
        assert_eq!(
            persisted_stack.main_window.as_deref(),
            Some("Ctrl+Alt+Shift+U")
        );
        assert_eq!(
            lock_unpoisoned(&backend.state).emitted_events,
            vec!["hotkey_preset", "hotkey_preset"]
        );

        // Invalid / unknown / control-char presets are rejected without touching registration.
        let reg_count_before = lock_unpoisoned(&backend.state).registered_hotkeys.len();
        for bad in ["", " ", "unknown", "Standard", "standard\n", "stack_only\0"] {
            assert!(matches!(
                adapter.apply(RemoteHostChange::HotkeyPreset(bad.into())),
                Err(RemoteHostError::Declined)
            ));
        }
        assert_eq!(
            lock_unpoisoned(&backend.state).registered_hotkeys.len(),
            reg_count_before
        );

        // Partial OS registration failure rolls back previous shortcuts and preserves state.
        {
            let mut st = lock_unpoisoned(&backend.state);
            st.fail_hotkey_preset = Some(HotkeyPresetId::Standard);
            st.fail_hotkey_partial = true;
        }
        assert!(matches!(
            adapter.apply(RemoteHostChange::HotkeyPreset("standard".into())),
            Err(RemoteHostError::Declined)
        ));
        assert_eq!(
            adapter.settings().hotkey_preset.as_deref(),
            Some("stack_only")
        );
        assert_eq!(
            read_unpoisoned(&prefs_arc).effective_hotkeys().preset,
            HotkeyPresetId::StackOnly
        );
        let reg_history = lock_unpoisoned(&backend.state).registered_hotkeys.clone();
        assert_eq!(
            reg_history.last().map(|hk| hk.preset),
            Some(HotkeyPresetId::StackOnly),
            "failed registration must roll back to previous hotkey preset"
        );
        assert_eq!(lock_unpoisoned(&backend.state).emitted_events.len(), 2);
    }

    #[test]
    fn auto_sync_toggle_persists_invokes_hook_and_confirms_via_settings() {
        let dir = tempfile::tempdir().unwrap();
        let backend = MockBackend::default();
        let (adapter, _, _) = make_adapter(dir.path(), DesktopPrefs::default(), backend.clone());

        assert_eq!(adapter.settings().auto_sync, Some(true));
        adapter.apply(RemoteHostChange::AutoSync(false)).unwrap();
        assert_eq!(adapter.settings().auto_sync, Some(false));
        assert!(!read_persisted_prefs(dir.path()).automatic_clipboard_sync);
        assert_eq!(lock_unpoisoned(&backend.state).auto_sync_calls, vec![false]);
        assert_eq!(
            lock_unpoisoned(&backend.state).emitted_events,
            vec!["auto_sync"]
        );

        adapter.apply(RemoteHostChange::AutoSync(true)).unwrap();
        assert_eq!(adapter.settings().auto_sync, Some(true));
        assert!(read_persisted_prefs(dir.path()).automatic_clipboard_sync);
        assert_eq!(
            lock_unpoisoned(&backend.state).auto_sync_calls,
            vec![false, true]
        );
        assert_eq!(
            lock_unpoisoned(&backend.state).emitted_events,
            vec!["auto_sync", "auto_sync"]
        );

        // Disk persistence failure rolls back clipboard watcher and prevents preference mutation.
        let bad_dir = dir.path().join("nonexistent-dir");
        let backend2 = MockBackend::default();
        let (failing_adapter, _, _) =
            make_adapter(&bad_dir, DesktopPrefs::default(), backend2.clone());
        assert!(matches!(
            failing_adapter.apply(RemoteHostChange::AutoSync(false)),
            Err(RemoteHostError::Declined)
        ));
        assert_eq!(failing_adapter.settings().auto_sync, Some(true));
        assert_eq!(
            lock_unpoisoned(&backend2.state).auto_sync_calls,
            vec![false, true]
        );
        assert_eq!(lock_unpoisoned(&backend2.state).tray_refresh_calls, 0);
        assert!(lock_unpoisoned(&backend2.state).emitted_events.is_empty());
    }

    #[test]
    fn local_only_statuses_have_all_six_unique_capabilities_and_zero_secret_or_path_leakage() {
        let dir = tempfile::tempdir().unwrap();
        let approvals_path = dir.path().join("plugin_approvals.json");
        assert_eq!(read_plugin_approval_indicator(&approvals_path), Some(false));

        std::fs::write(
            &approvals_path,
            r#"{"approved_versions":{"secret-plugin":"/very/secret/path"},"approved_digests":{"secret-plugin":"deadbeef"}}"#,
        )
        .unwrap();
        assert_eq!(read_plugin_approval_indicator(&approvals_path), Some(true));

        let corrupt_path = dir.path().join("corrupt_approvals.json");
        std::fs::write(&corrupt_path, "{broken json").unwrap();
        assert_eq!(read_plugin_approval_indicator(&corrupt_path), None);

        let oversized_path = dir.path().join("oversized_approvals.json");
        std::fs::write(&oversized_path, vec![b' '; (MAX_PLUGIN_APPROVALS_BYTES + 1) as usize])
            .unwrap();
        assert_eq!(read_plugin_approval_indicator(&oversized_path), None);

        let backend = MockBackend::default();
        {
            let mut st = lock_unpoisoned(&backend.state);
            st.display_session = RemoteDisplaySession::Wayland;
            st.os_accessibility = Some(true);
            st.os_permissions = Some(true);
            st.mcp_running = true;
            st.script_plugin_approved = read_plugin_approval_indicator(&approvals_path);
        }

        let prefs = DesktopPrefs {
            relay_token: Some("super-secret-relay-token-999".into()),
            download_dir: Some("/Users/alice/PrivateQuickSaveFolder".into()),
            mcp_enabled: true,
            ..DesktopPrefs::default()
        };
        let (adapter, _, _) = make_adapter(dir.path(), prefs, backend);
        let settings = adapter.settings();

        assert_eq!(settings.local_only_statuses.len(), 6);
        let unique_caps: HashSet<_> = settings
            .local_only_statuses
            .iter()
            .map(|s| serde_json::to_string(&s.capability).unwrap())
            .collect();
        assert_eq!(unique_caps.len(), 6);

        let by_cap: HashMap<_, _> = settings
            .local_only_statuses
            .iter()
            .map(|s| (serde_json::to_string(&s.capability).unwrap(), s.enabled))
            .collect();
        assert_eq!(by_cap["\"os_accessibility\""], Some(true));
        assert_eq!(by_cap["\"mcp_server_auth\""], Some(true));
        assert_eq!(by_cap["\"script_plugin_approval\""], Some(true));
        assert_eq!(by_cap["\"quick_save_folder\""], Some(true));
        assert_eq!(by_cap["\"backup_passphrase\""], Some(false));
        assert_eq!(by_cap["\"os_permissions\""], Some(true));

        // Build full RemoteHostSnapshot and verify valid_settings() and zero secret/path leakage.
        let snapshot = RemoteHostSnapshot {
            host_device_id: unisync_protocol::DeviceId([7; 16]),
            host_name: "Workstation".into(),
            platform: RemoteHostPlatform::Linux,
            display_session: settings.display_session,
            online: true,
            last_seen_ms: 1_700_000_000_000,
            authorized: true,
            granted_scopes: vec![
                RemoteControlScope::Startup,
                RemoteControlScope::Hotkeys,
                RemoteControlScope::WorkSafe,
                RemoteControlScope::SyncPolicy,
                RemoteControlScope::DiagnosticsRead,
            ],
            startup_enabled: settings.startup_enabled,
            hotkey_preset: settings.hotkey_preset,
            available_hotkey_presets: settings.available_hotkey_presets,
            work_safe: Some(false),
            auto_sync: settings.auto_sync,
            incoming_mode: Some(unisync_protocol::ClipboardDownloadMode::SizeLimit),
            limit_bytes: Some(1024),
            local_only_statuses: settings.local_only_statuses,
        };
        assert!(snapshot.valid_settings());

        let wire = serde_json::to_string(&snapshot).unwrap();
        assert!(!wire.contains("super-secret-relay-token-999"));
        assert!(!wire.contains("PrivateQuickSaveFolder"));
        assert!(!wire.contains("secret-plugin"));
        assert!(!wire.contains("deadbeef"));
        assert!(!wire.contains("14130"));
    }

    async fn start_test_engine(
        dir: &Path,
        name: &str,
        platform: PlatformKind,
    ) -> Arc<UniSyncEngine> {
        let mut cfg = EngineConfig::default_for(dir.to_path_buf(), name.to_string(), platform);
        cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;
        cfg.url_previews_enabled = false;
        UniSyncEngine::start(cfg).await.expect("start engine")
    }

    async fn pair_engines(host: &Arc<UniSyncEngine>, peer: &Arc<UniSyncEngine>) {
        let offer = host
            .start_pairing_acceptor(PairingMode::Pin6, 60)
            .expect("start pairing");
        let pin = offer.pin6.expect("pin6");
        peer.pair_with_pin(host.local_quic_addr(), &pin)
            .await
            .expect("pair with pin");
        let host_id = host.device_id();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while !peer
                .connected_peers()
                .await
                .iter()
                .any(|(id, _)| *id == host_id)
            {
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("paired peer connected to host");
    }

    #[tokio::test]
    async fn live_engine_integration_with_desktop_remote_host_adapter_and_grant_isolation() {
        let dir = tempfile::tempdir().unwrap();
        let host_dir = dir.path().join("host");
        std::fs::create_dir_all(&host_dir).unwrap();

        let host = start_test_engine(&host_dir, "Desktop Host", PlatformKind::Windows).await;
        let phone =
            start_test_engine(&dir.path().join("phone"), "Personal iPhone", PlatformKind::Ios)
                .await;
        let desktop_peer = start_test_engine(
            &dir.path().join("laptop"),
            "Second Laptop",
            PlatformKind::MacOs,
        )
        .await;
        let team_phone = start_test_engine(
            &dir.path().join("team-phone"),
            "Teammate Android",
            PlatformKind::Android,
        )
        .await;

        pair_engines(&host, &phone).await;
        pair_engines(&host, &desktop_peer).await;

        let team = host
            .create_team_circle(CreateTeamCircleParams::default())
            .expect("create team circle");
        team_phone
            .join_team_circle_room_code(
                team.team_circle_id,
                host.local_quic_addr(),
                &team.room_code.expect("room code"),
            )
            .await
            .expect("join team");

        let backend = MockBackend::default();
        let initial_hotkeys =
            HotkeyPrefs::for_preset(HotkeyPresetId::Standard, TargetPlatform::current());
        let initial_prefs = DesktopPrefs {
            hotkey: initial_hotkeys.legacy_hotkey(),
            hotkeys: Some(initial_hotkeys),
            ..DesktopPrefs::default()
        };
        let (adapter, _, _) = make_adapter(&host_dir, initial_prefs, backend.clone());
        host.set_remote_host_delegate(Some(Arc::new(adapter)));

        // Eligible controllers must strictly include ONLY Personal Circle mobile devices.
        let initial_state =
            crate::v5_commands::remote_control::load_remote_control_grants_state(&host)
                .await
                .expect("load grants state");
        assert!(initial_state.grants.is_empty());
        assert_eq!(initial_state.eligible_peers.len(), 1);
        assert_eq!(
            initial_state.eligible_peers[0].device_id,
            phone.device_id().to_hex()
        );
        assert_eq!(initial_state.eligible_peers[0].platform, "Ios");
        assert!(initial_state.eligible_peers[0].grant.is_none());

        // Grant all 5 scopes to the personal phone.
        let all_scopes = vec![
            RemoteControlScope::Startup,
            RemoteControlScope::Hotkeys,
            RemoteControlScope::WorkSafe,
            RemoteControlScope::SyncPolicy,
            RemoteControlScope::DiagnosticsRead,
        ];
        let grant = host
            .set_remote_grant(phone.device_id(), all_scopes.clone(), "Personal iPhone".into())
            .expect("set remote grant");
        assert_eq!(grant.granted_scopes, all_scopes);
        assert_eq!(host.list_remote_grants().unwrap().len(), 1);

        // Team-only phone is forbidden even though it is on Android and in a Team Circle.
        assert_eq!(
            team_phone
                .request_remote_control(host.device_id(), RemoteControlAction::FetchSnapshot)
                .await
                .status,
            RemoteControlResultStatus::TeamPeerForbidden
        );

        // Live RPC: Startup, HotkeyPreset, AutoSync, and LocalOnly rejection.
        let snap_reply = phone
            .request_remote_control(host.device_id(), RemoteControlAction::FetchSnapshot)
            .await;
        assert_eq!(snap_reply.status, RemoteControlResultStatus::Confirmed);
        let snap = snap_reply.snapshot.expect("snapshot");
        assert!(snap.valid_settings());
        assert_eq!(snap.local_only_statuses.len(), 6);
        assert_eq!(snap.startup_enabled, Some(false));
        assert_eq!(snap.hotkey_preset.as_deref(), Some("standard"));
        assert_eq!(snap.auto_sync, Some(true));

        let startup_reply = phone
            .request_remote_control(host.device_id(), RemoteControlAction::SetStartup(true))
            .await;
        assert_eq!(startup_reply.status, RemoteControlResultStatus::Confirmed);
        assert_eq!(startup_reply.snapshot.unwrap().startup_enabled, Some(true));
        assert!(read_persisted_prefs(&host_dir).autostart);

        let hk_reply = phone
            .request_remote_control(
                host.device_id(),
                RemoteControlAction::SetHotkeyPreset("plain_text_purist".into()),
            )
            .await;
        assert_eq!(hk_reply.status, RemoteControlResultStatus::Confirmed);
        assert_eq!(
            hk_reply.snapshot.unwrap().hotkey_preset.as_deref(),
            Some("plain_text_purist")
        );
        assert_eq!(
            read_persisted_prefs(&host_dir).effective_hotkeys().preset,
            HotkeyPresetId::PlainTextPurist
        );

        let auto_sync_reply = phone
            .request_remote_control(host.device_id(), RemoteControlAction::SetAutoSync(false))
            .await;
        assert_eq!(auto_sync_reply.status, RemoteControlResultStatus::Confirmed);
        assert_eq!(auto_sync_reply.snapshot.unwrap().auto_sync, Some(false));
        assert!(!read_persisted_prefs(&host_dir).automatic_clipboard_sync);

        let local_only_reply = phone
            .request_remote_control(
                host.device_id(),
                RemoteControlAction::SetLocalOnly(LocalOnlyCapability::McpServerAuth),
            )
            .await;
        assert_eq!(
            local_only_reply.status,
            RemoteControlResultStatus::LocalApprovalRequired
        );

        assert_eq!(
            lock_unpoisoned(&backend.state).emitted_events,
            vec!["startup", "hotkey_preset", "auto_sync"]
        );

        // Revoke grant -> immediately unauthorized.
        assert!(host.revoke_remote_grant(phone.device_id()).unwrap());
        assert!(host.list_remote_grants().unwrap().is_empty());
        assert_eq!(
            phone
                .request_remote_control(host.device_id(), RemoteControlAction::FetchSnapshot)
                .await
                .status,
            RemoteControlResultStatus::Unauthorized
        );

        // Clearing delegate disables host controls cleanly on shutdown.
        host.set_remote_host_delegate(None);
        host.shutdown();
        phone.shutdown();
        desktop_peer.shutdown();
        team_phone.shutdown();
    }

    #[tokio::test]
    async fn h1_shutdown_during_inflight_remote_operation_completes_without_deadlock() {
        // Simulates Tauri's main-thread dispatcher (which global-shortcut 2.4.1 & menu calls
        // block on via recv()) racing against Quit while UniSyncEngine holds remote_control.host.
        struct BlockingMainThreadBackend {
            shutting_down: Arc<AtomicBool>,
            main_tx: std::sync::mpsc::Sender<Box<dyn FnOnce() + Send>>,
            entered_tx: Mutex<Option<std::sync::mpsc::SyncSender<()>>>,
            register_calls: Arc<std::sync::atomic::AtomicUsize>,
            main_dispatches: Arc<std::sync::atomic::AtomicUsize>,
        }

        impl RemoteHostBackend for BlockingMainThreadBackend {
            fn display_session(&self) -> RemoteDisplaySession {
                RemoteDisplaySession::Native
            }
            fn hotkey_target_platform(&self) -> TargetPlatform {
                TargetPlatform::Windows
            }
            fn os_autostart(&self) -> Option<bool> {
                None
            }
            fn apply_os_autostart(&self, _enabled: bool) -> Result<(), String> {
                if self.shutting_down.load(Ordering::Acquire) {
                    return Err("Desktop host is shutting down.".into());
                }
                Ok(())
            }
            fn register_hotkeys(
                &self,
                prefs: &HotkeyPrefs,
            ) -> Result<HotkeyRegistrationReport, String> {
                self.register_calls.fetch_add(1, Ordering::AcqRel);
                if self.shutting_down.load(Ordering::Acquire) {
                    return Err("Desktop host is shutting down.".into());
                }
                if let Some(tx) = lock_unpoisoned(&self.entered_tx).take() {
                    let _ = tx.send(());
                }
                self.main_dispatches.fetch_add(1, Ordering::AcqRel);
                let (reply_tx, reply_rx) = std::sync::mpsc::sync_channel::<()>(1);
                self.main_tx
                    .send(Box::new(move || {
                        let _ = reply_tx.send(());
                    }))
                    .map_err(|_| "main thread event loop closed".to_string())?;
                reply_rx
                    .recv_timeout(Duration::from_secs(5))
                    .map_err(|_| "timed out waiting on main thread".to_string())?;
                Ok(HotkeyRegistrationReport {
                    registered: prefs.bindings().into_iter().map(|(a, _)| a).collect(),
                    failed: Vec::new(),
                })
            }
            fn request_tray_refresh(&self) {}
            fn os_accessibility_status(&self) -> Option<bool> {
                None
            }
            fn os_permissions_status(&self) -> Option<bool> {
                None
            }
            fn mcp_running(&self) -> bool {
                false
            }
            fn script_plugin_approved(&self) -> Option<bool> {
                Some(false)
            }
            fn emit_settings_changed(&self, _change: &'static str) {}
        }

        let dir = tempfile::tempdir().unwrap();
        let host_dir = dir.path().join("host");
        std::fs::create_dir_all(&host_dir).unwrap();

        let host = start_test_engine(&host_dir, "Desktop Host", PlatformKind::Windows).await;
        let phone =
            start_test_engine(&dir.path().join("phone"), "Personal Phone", PlatformKind::Ios)
                .await;
        pair_engines(&host, &phone).await;
        host.set_remote_grant(
            phone.device_id(),
            vec![
                RemoteControlScope::Hotkeys,
                RemoteControlScope::SyncPolicy,
                RemoteControlScope::Startup,
            ],
            "Personal Phone".into(),
        )
        .expect("grant scopes");

        let shutting_down = Arc::new(AtomicBool::new(false));
        let (main_tx, main_rx) = std::sync::mpsc::channel::<Box<dyn FnOnce() + Send>>();
        let (entered_tx, entered_rx) = std::sync::mpsc::sync_channel::<()>(1);
        let register_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let main_dispatches = Arc::new(std::sync::atomic::AtomicUsize::new(0));

        let initial_hotkeys =
            HotkeyPrefs::for_preset(HotkeyPresetId::Standard, TargetPlatform::current());
        let prefs = Arc::new(RwLock::new(DesktopPrefs {
            hotkey: initial_hotkeys.legacy_hotkey(),
            hotkeys: Some(initial_hotkeys),
            ..DesktopPrefs::default()
        }));
        let prefs_writer = Arc::new(Mutex::new(()));
        let hotkey_registered = Arc::new(AtomicBool::new(true));
        let effective_os = Arc::new(Mutex::new(EffectiveOsSettings::new(
            Some(false),
            Some(HotkeyPresetId::Standard),
        )));
        let auto_sync = Arc::new(AutoSyncCoordinator::new(
            Some(true),
            Arc::clone(&shutting_down),
            Arc::new(MockBackend::default()),
        ));

        let backend = BlockingMainThreadBackend {
            shutting_down: Arc::clone(&shutting_down),
            main_tx: main_tx.clone(),
            entered_tx: Mutex::new(Some(entered_tx)),
            register_calls: Arc::clone(&register_calls),
            main_dispatches: Arc::clone(&main_dispatches),
        };
        let adapter = Arc::new(DesktopRemoteHostAdapter::new(
            Arc::clone(&prefs),
            Arc::clone(&prefs_writer),
            host_dir.clone(),
            Arc::clone(&hotkey_registered),
            Arc::clone(&effective_os),
            Arc::clone(&auto_sync),
            Arc::clone(&shutting_down),
            backend,
        ));
        host.set_remote_host_delegate(Some(adapter.clone()));

        // Spawn live remote hotkey preset RPC that will hold `host.remote_control.host` mutex
        // while synchronously waiting on the simulated main thread.
        let phone_clone = Arc::clone(&phone);
        let host_id = host.device_id();
        let rpc_task = tokio::spawn(async move {
            phone_clone
                .request_remote_control(
                    host_id,
                    RemoteControlAction::SetHotkeyPreset("plain_text_purist".into()),
                )
                .await
        });

        // Simulated main UI thread executes Quit sequence the instant the remote op is in-flight:
        // sets shutting_down=true, detaches delegate OFF the main thread, then pumps main queue.
        let host_for_main = Arc::clone(&host);
        let shutdown_for_main = Arc::clone(&shutting_down);
        let main_thread = std::thread::spawn(move || {
            entered_rx
                .recv_timeout(Duration::from_secs(5))
                .expect("remote op must enter in-flight main-thread dispatch");

            // Step 1 & 2 of H1: flip atomic shutdown flag first, detach delegate OFF main thread.
            shutdown_for_main.store(true, Ordering::SeqCst);
            let detach_handle = crate::detach_remote_host_delegate_async(host_for_main);

            // Main thread remains free to service the pending main-thread closure without deadlock.
            let closure = main_rx
                .recv_timeout(Duration::from_secs(5))
                .expect("main thread must receive in-flight dispatch");
            closure();

            // Background detach finishes once the in-flight RPC releases `remote_control.host`.
            let (done_tx, done_rx) = std::sync::mpsc::sync_channel::<()>(1);
            std::thread::spawn(move || {
                detach_handle.join().expect("detach thread panicked");
                let _ = done_tx.send(());
            });
            done_rx
                .recv_timeout(Duration::from_secs(5))
                .expect("delegate detach must complete without deadlock");
        });

        let rpc_reply = tokio::time::timeout(Duration::from_secs(5), rpc_task)
            .await
            .expect("in-flight remote RPC must not deadlock during shutdown")
            .expect("rpc task panicked");
        main_thread
            .join()
            .expect("simulated main thread must exit cleanly without deadlock");

        assert_eq!(
            rpc_reply.status,
            RemoteControlResultStatus::UnsupportedOnPlatform
        );
        // Exactly 1 register call (the in-flight one) and ZERO rollback dispatch after shutdown.
        assert_eq!(register_calls.load(Ordering::Acquire), 1);
        assert_eq!(main_dispatches.load(Ordering::Acquire), 1);
        assert_eq!(
            read_unpoisoned(&prefs).effective_hotkeys().preset,
            HotkeyPresetId::Standard
        );

        // Once shutting_down=true, subsequent delegate calls reject immediately without ever
        // dispatching to the (now stopped) main thread.
        assert!(matches!(
            adapter.apply(RemoteHostChange::HotkeyPreset("stack_only".into())),
            Err(RemoteHostError::UnsupportedOnPlatform)
        ));
        assert!(matches!(
            adapter.apply(RemoteHostChange::AutoSync(false)),
            Err(RemoteHostError::UnsupportedOnPlatform)
        ));
        assert!(matches!(
            adapter.apply(RemoteHostChange::Startup(true)),
            Err(RemoteHostError::UnsupportedOnPlatform)
        ));
        assert_eq!(main_dispatches.load(Ordering::Acquire), 1);

        host.shutdown();
        phone.shutdown();
    }

    #[test]
    fn h2_interleaved_delayed_enable_and_newer_disable_converges_to_disabled() {
        // Part A: Stale sequence ticket (delayed remote enable seq=1) must be rejected when a
        // newer local disable (seq=2) has already been issued/applied, never touching the watcher.
        let backend = MockBackend::default();
        let shutting_down = Arc::new(AtomicBool::new(false));
        let coordinator = Arc::new(AutoSyncCoordinator::new(
            Some(true),
            Arc::clone(&shutting_down),
            Arc::new(backend.clone()),
        ));

        let stale_enable_ticket = coordinator.issue_ticket(true).expect("issue seq 1");
        let newer_disable_ticket = coordinator.issue_ticket(false).expect("issue seq 2");
        assert!(newer_disable_ticket.seq > stale_enable_ticket.seq);

        let disable_done = Arc::new(Barrier::new(2));
        let coord_t1 = Arc::clone(&coordinator);
        let barrier_t1 = Arc::clone(&disable_done);
        let delayed_enable_thread = std::thread::spawn(move || {
            // Deterministically wait until newer disable (seq=2) finishes before attempting seq=1.
            barrier_t1.wait();
            coord_t1.apply_ticket(stale_enable_ticket)
        });

        let applied_disable = coordinator
            .apply_ticket(newer_disable_ticket)
            .expect("newer disable must succeed");
        assert!(!applied_disable);
        disable_done.wait();

        let stale_result = delayed_enable_thread.join().expect("thread panicked");
        assert!(matches!(
            stale_result,
            Err(AutoSyncError::StaleSequence {
                requested_seq: 1,
                latest_seq: 2,
                effective_enabled: Some(false),
            })
        ));
        assert_eq!(coordinator.effective_enabled(), Some(false));
        assert!(!lock_unpoisoned(&backend.state).current_watcher_auto_sync);
        assert_eq!(
            lock_unpoisoned(&backend.state).auto_sync_calls,
            vec![false],
            "delayed stale enable must never overwrite the clipboard watcher"
        );

        // Part B: End-to-end concurrent remote enable (paused inside watcher apply on a barrier)
        // vs newer local disable through the single coordinator + transactional prefs store.
        struct BarrierWatcherApplier {
            watcher_state: Arc<AtomicBool>,
            call_log: Arc<Mutex<Vec<bool>>>,
            entered_enable_tx: Mutex<Option<std::sync::mpsc::SyncSender<()>>>,
            release_enable_rx: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
        }

        impl AutoSyncApplier for BarrierWatcherApplier {
            fn apply_watcher(&self, req: &AutoSyncApplyRequest) -> Result<bool, AutoSyncError> {
                let enabled = req.desired;
                if enabled {
                    if let Some(tx) = lock_unpoisoned(&self.entered_enable_tx).take() {
                        let _ = tx.send(());
                    }
                    if let Some(rx) = lock_unpoisoned(&self.release_enable_rx).take() {
                        rx.recv_timeout(Duration::from_secs(5))
                            .map_err(|_| AutoSyncError::WorkerFailed("barrier timed out".into()))?;
                    }
                }
                self.watcher_state.store(enabled, Ordering::SeqCst);
                lock_unpoisoned(&self.call_log).push(enabled);
                Ok(enabled)
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let watcher_state = Arc::new(AtomicBool::new(false));
        let call_log = Arc::new(Mutex::new(Vec::new()));
        let (entered_tx, entered_rx) = std::sync::mpsc::sync_channel::<()>(1);
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();

        let applier = Arc::new(BarrierWatcherApplier {
            watcher_state: Arc::clone(&watcher_state),
            call_log: Arc::clone(&call_log),
            entered_enable_tx: Mutex::new(Some(entered_tx)),
            release_enable_rx: Mutex::new(Some(release_rx)),
        });

        let initial_prefs = DesktopPrefs {
            automatic_clipboard_sync: false,
            ..DesktopPrefs::default()
        };
        write_desktop_prefs_to_dir(dir.path(), &initial_prefs).unwrap();

        let prefs = Arc::new(RwLock::new(initial_prefs));
        let prefs_writer = Arc::new(Mutex::new(()));
        let shutting_down2 = Arc::new(AtomicBool::new(false));
        let coord2 = Arc::new(AutoSyncCoordinator::new(
            Some(false),
            Arc::clone(&shutting_down2),
            applier,
        ));
        let backend2 = MockBackend::default();
        let adapter = Arc::new(DesktopRemoteHostAdapter::new(
            Arc::clone(&prefs),
            Arc::clone(&prefs_writer),
            dir.path().to_path_buf(),
            Arc::new(AtomicBool::new(true)),
            Arc::new(Mutex::new(EffectiveOsSettings::new(
                Some(false),
                Some(HotkeyPresetId::Standard),
            ))),
            Arc::clone(&coord2),
            Arc::clone(&shutting_down2),
            backend2,
        ));

        let adapter_for_remote = Arc::clone(&adapter);
        let remote_enable =
            std::thread::spawn(move || adapter_for_remote.apply(RemoteHostChange::AutoSync(true)));

        // Wait deterministically until remote enable is executing inside watcher apply.
        entered_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("remote enable must reach watcher applier");

        // Launch newer local disable while remote enable is still in-flight, then release enable.
        let prefs_local = Arc::clone(&prefs);
        let writer_local = Arc::clone(&prefs_writer);
        let dir_local = dir.path().to_path_buf();
        let coord_local = Arc::clone(&coord2);
        let local_disable = std::thread::spawn(move || {
            transition_auto_sync(&prefs_local, &writer_local, &dir_local, &coord_local, false)
        });

        release_tx.send(()).expect("release delayed enable");
        remote_enable
            .join()
            .expect("remote thread panicked")
            .expect("remote enable finishes in order before local disable");
        let local_res = local_disable
            .join()
            .expect("local thread panicked")
            .expect("newer local disable must confirm");
        assert!(!local_res);

        // Both effective watcher state, snapshot, in-memory prefs, and disk prefs converge to false.
        assert!(!watcher_state.load(Ordering::SeqCst));
        assert_eq!(coord2.effective_enabled(), Some(false));
        assert_eq!(adapter.settings().auto_sync, Some(false));
        assert!(!read_unpoisoned(&prefs).automatic_clipboard_sync);
        assert!(!read_persisted_prefs(dir.path()).automatic_clipboard_sync);
        assert_eq!(*lock_unpoisoned(&call_log), vec![true, false]);
    }

    #[test]
    fn h2_channel_send_and_worker_failures_are_never_ignored_and_roll_back_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let initial_prefs = DesktopPrefs {
            automatic_clipboard_sync: true,
            ..DesktopPrefs::default()
        };
        write_desktop_prefs_to_dir(dir.path(), &initial_prefs).unwrap();

        // 1. Closed worker channel must return ChannelClosed and NEVER confirm disable.
        let (tx, rx) = std::sync::mpsc::channel::<AutoSyncWorkerMsg>();
        drop(rx);
        let shutting_down = Arc::new(AtomicBool::new(false));
        let applier = Arc::new(ChannelAutoSyncApplier::with_timeout(
            tx,
            Arc::clone(&shutting_down),
            Duration::from_millis(250),
        ));
        let coord = Arc::new(AutoSyncCoordinator::new(
            Some(true),
            Arc::clone(&shutting_down),
            applier,
        ));
        let prefs = Arc::new(RwLock::new(initial_prefs.clone()));
        let prefs_writer = Arc::new(Mutex::new(()));
        let err = transition_auto_sync(&prefs, &prefs_writer, dir.path(), &coord, false)
            .expect_err("closed worker channel must never confirm disable");
        assert_eq!(err, AutoSyncError::ChannelClosed);
        assert!(read_unpoisoned(&prefs).automatic_clipboard_sync);
        assert!(read_persisted_prefs(dir.path()).automatic_clipboard_sync);
        assert_eq!(coord.effective_enabled(), Some(true));

        // 2. Worker dropping reply sender (simulated panic/crash) returns WorkerFailed.
        let (tx2, rx2) = std::sync::mpsc::channel::<AutoSyncWorkerMsg>();
        let crashing_worker = std::thread::spawn(move || {
            if let Ok(AutoSyncWorkerMsg::Apply { reply, .. }) = rx2.recv() {
                drop(reply);
            }
        });
        let applier2 = Arc::new(ChannelAutoSyncApplier::with_timeout(
            tx2,
            Arc::clone(&shutting_down),
            Duration::from_millis(250),
        ));
        let coord2 = Arc::new(AutoSyncCoordinator::new(
            Some(true),
            Arc::clone(&shutting_down),
            applier2,
        ));
        let err2 = transition_auto_sync(&prefs, &prefs_writer, dir.path(), &coord2, false)
            .expect_err("worker disconnect must never confirm disable");
        assert!(matches!(err2, AutoSyncError::WorkerFailed(_)));
        crashing_worker.join().unwrap();
        assert!(read_unpoisoned(&prefs).automatic_clipboard_sync);
        assert!(read_persisted_prefs(dir.path()).automatic_clipboard_sync);
        assert_eq!(
            coord2.effective_enabled(),
            None,
            "lost worker ack must invalidate cached effective state to None"
        );
    }

    #[test]
    fn h2_timed_out_enable_invalidates_cache_cancels_or_reconciles_worker_and_subsequent_disable_converges(
    ) {
        // Reproduces BOTH H2 variants deterministically:
        // Case A: Initial Disabled -> Enable times out BEFORE worker enters watcher apply ->
        //         delayed worker runs and skips cancelled ticket -> subsequent Disable explicitly
        //         runs (no stale-cache early return) -> watcher, coordinator, memory, disk Disabled.
        // Case B: Initial Disabled -> Enable enters watcher apply and blocks past timeout ->
        //         caller times out & invalidates cache -> delayed worker finishes applying `true`,
        //         detects cancellation/lost ack, and reconciles watcher back to `false` ->
        //         subsequent Disable explicitly runs -> watcher, coordinator, memory, disk Disabled.
        for timeout_during_apply in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let initial_prefs = DesktopPrefs {
                automatic_clipboard_sync: false,
                ..DesktopPrefs::default()
            };
            write_desktop_prefs_to_dir(dir.path(), &initial_prefs).unwrap();

            let actual_watcher = Arc::new(AtomicBool::new(false));
            let watcher_calls = Arc::new(Mutex::new(Vec::<bool>::new()));
            let shutting_down = Arc::new(AtomicBool::new(false));
            let (tx, rx) = std::sync::mpsc::channel::<AutoSyncWorkerMsg>();
            let (worker_started_tx, worker_started_rx) = std::sync::mpsc::sync_channel::<()>(1);
            let (release_worker_tx, release_worker_rx) = std::sync::mpsc::channel::<()>();

            let watcher_for_worker = Arc::clone(&actual_watcher);
            let calls_for_worker = Arc::clone(&watcher_calls);
            let shutdown_for_worker = Arc::clone(&shutting_down);
            let (worker_ready_tx, worker_ready_rx) = std::sync::mpsc::sync_channel::<()>(1);
            let worker = std::thread::spawn(move || {
                let _ = worker_ready_tx.send(());
                if !timeout_during_apply {
                    // Case A: block BEFORE reading the queued Enable message until caller times out.
                    let _ = worker_started_tx.send(());
                    let _ = release_worker_rx.recv_timeout(Duration::from_secs(5));
                }
                let mut blocked_first_enable = false;
                run_auto_sync_worker(rx, shutdown_for_worker, move |enabled| {
                    if timeout_during_apply && enabled && !blocked_first_enable {
                        blocked_first_enable = true;
                        // Case B: block INSIDE apply_fn until caller has timed out and cancelled!
                        let _ = worker_started_tx.send(());
                        let _ = release_worker_rx.recv_timeout(Duration::from_secs(5));
                    }
                    watcher_for_worker.store(enabled, Ordering::SeqCst);
                    lock_unpoisoned(&calls_for_worker).push(enabled);
                    Ok(enabled)
                });
            });

            worker_ready_rx
                .recv_timeout(Duration::from_secs(5))
                .expect("worker thread spawned");
            if !timeout_during_apply {
                worker_started_rx
                    .recv_timeout(Duration::from_secs(5))
                    .expect("worker started");
            }

            let timeout = if timeout_during_apply {
                Duration::from_millis(150)
            } else {
                Duration::from_millis(40)
            };
            let applier = Arc::new(ChannelAutoSyncApplier::with_timeout(
                tx,
                Arc::clone(&shutting_down),
                timeout,
            ));
            let coord = Arc::new(AutoSyncCoordinator::new(
                Some(false),
                Arc::clone(&shutting_down),
                applier,
            ));
            let prefs = Arc::new(RwLock::new(initial_prefs));
            let prefs_writer = Arc::new(Mutex::new(()));

            // Step 1: Enable times out while worker is delayed.
            let enable_err = transition_auto_sync(&prefs, &prefs_writer, dir.path(), &coord, true)
                .expect_err("delayed enable must time out");
            assert!(matches!(enable_err, AutoSyncError::WorkerFailed(_)));

            if timeout_during_apply {
                // Worker deterministically entered apply_fn before the 150ms timeout expired.
                worker_started_rx
                    .recv_timeout(Duration::from_secs(5))
                    .expect("worker entered apply_fn");
            }

            // Coordinator MUST have invalidated cached effective state immediately on timeout.
            assert_eq!(
                coord.effective_enabled(),
                None,
                "timeout must invalidate cached effective_enabled to None"
            );
            assert!(!read_unpoisoned(&prefs).automatic_clipboard_sync);
            assert!(!read_persisted_prefs(dir.path()).automatic_clipboard_sync);

            // Step 2: Release delayed worker so it finishes processing the timed-out Enable.
            release_worker_tx.send(()).expect("release delayed worker");

            // Step 3: Subsequent Disable MUST NOT early-return from stale cache; it must run
            // through the worker and converge the actual watcher, coordinator, memory, and disk.
            let disable_res =
                transition_auto_sync(&prefs, &prefs_writer, dir.path(), &coord, false)
                    .expect("subsequent disable must execute and converge");
            assert!(!disable_res);

            coord.shutdown();
            worker.join().expect("auto-sync worker panicked");

            assert!(
                !actual_watcher.load(Ordering::SeqCst),
                "ACTUAL clipboard watcher must be Disabled (timeout_during_apply={timeout_during_apply})"
            );
            assert_eq!(coord.effective_enabled(), Some(false));
            assert!(!read_unpoisoned(&prefs).automatic_clipboard_sync);
            assert!(!read_persisted_prefs(dir.path()).automatic_clipboard_sync);

            let recorded_calls = lock_unpoisoned(&watcher_calls).clone();
            if !timeout_during_apply {
                // Cancelled pre-apply Enable was skipped completely; only Disable ran!
                assert_eq!(recorded_calls, vec![false]);
            } else {
                // Mid-apply Enable ran -> worker reconciled back to false -> subsequent Disable ran!
                assert_eq!(recorded_calls, vec![true, false, false]);
            }
        }
    }

    #[test]
    fn h2_failed_persist_after_timeout_restores_the_committed_watcher() {
        let dir = tempfile::tempdir().unwrap();
        let initial = DesktopPrefs {
            automatic_clipboard_sync: false,
            ..DesktopPrefs::default()
        };
        write_desktop_prefs_to_dir(dir.path(), &initial).unwrap();
        // Fail the next atomic write without disturbing the committed file.
        std::fs::create_dir(dir.path().join("desktop_prefs.json.bak")).unwrap();
        let prefs = Arc::new(RwLock::new(initial));
        let writer = Arc::new(Mutex::new(()));
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::channel();
        let mut coord = AutoSyncCoordinator::new(
            Some(false),
            stop.clone(),
            Arc::new(ChannelAutoSyncApplier::with_timeout(
                tx.clone(),
                stop.clone(),
                Duration::from_millis(10),
            )),
        );

        // Hold the worker until the first enable has definitely timed out.
        assert!(matches!(
            transition_auto_sync(&prefs, &writer, dir.path(), &coord, true),
            Err(AutoSyncError::WorkerFailed(_))
        ));
        assert_eq!(coord.effective_enabled(), None);
        coord.applier = Arc::new(ChannelAutoSyncApplier::new(tx, stop.clone()));
        let worker = std::thread::spawn(move || {
            let mut calls = Vec::new();
            run_auto_sync_worker(rx, stop, |enabled| {
                calls.push(enabled);
                Ok(enabled)
            });
            calls
        });
        let retry = transition_auto_sync(&prefs, &writer, dir.path(), &coord, true);
        coord.shutdown();
        assert_eq!(worker.join().unwrap(), vec![true, false]);
        assert!(matches!(retry, Err(AutoSyncError::PersistFailed(_))));
        assert_eq!(coord.effective_enabled(), Some(false));
        assert!(!read_unpoisoned(&prefs).automatic_clipboard_sync);
        assert!(!read_persisted_prefs(dir.path()).automatic_clipboard_sync);
    }

    #[test]
    fn h2_worker_restores_watcher_when_acknowledgement_cannot_be_delivered() {
        let (tx, rx) = std::sync::mpsc::channel();
        let (reply, receiver) = std::sync::mpsc::sync_channel(0);
        tx.send(AutoSyncWorkerMsg::Apply {
            ticket_seq: 1,
            desired: true,
            cancelled: Arc::new(AtomicBool::new(false)),
            latest_seq: Arc::new(AtomicU64::new(1)),
            committed_desired: Arc::new(AtomicBool::new(false)),
            reply,
        })
        .unwrap();
        drop(tx);
        let mut receiver = Some(receiver);
        let mut calls = Vec::new();
        run_auto_sync_worker(rx, Arc::new(AtomicBool::new(false)), |enabled| {
            calls.push(enabled);
            // Lose the caller during apply, without setting the cancellation flag.
            drop(receiver.take());
            Ok(enabled)
        });
        assert_eq!(calls, vec![true, false]);
    }

    #[test]
    fn h3_concurrent_local_appearance_and_remote_autosync_disable_preserve_both_in_memory_and_on_disk(
    ) {
        let dir = tempfile::tempdir().unwrap();
        let initial = DesktopPrefs {
            automatic_clipboard_sync: true,
            autostart: false,
            ..DesktopPrefs::default()
        };
        write_desktop_prefs_to_dir(dir.path(), &initial).unwrap();

        let backend = MockBackend::default();
        let harness = make_adapter_harness(
            dir.path(),
            initial,
            backend.clone(),
            EffectiveOsSettings::new(Some(false), Some(HotkeyPresetId::Standard)),
        );
        let adapter = Arc::new(harness.adapter);

        // Run multiple deterministic barrier-synchronized rounds racing local appearance saves
        // against remote auto-sync disable and startup toggle.
        let start_barrier = Arc::new(Barrier::new(3));

        let prefs_local = Arc::clone(&harness.prefs);
        let writer_local = Arc::clone(&harness.prefs_writer);
        let dir_local = dir.path().to_path_buf();
        let b_local = Arc::clone(&start_barrier);
        let local_appearance_thread = std::thread::spawn(move || {
            b_local.wait();
            for step in 0..16 {
                let next_appearance = crate::Appearance {
                    theme: if step % 2 == 0 {
                        crate::Theme::Dark
                    } else {
                        crate::Theme::Light
                    },
                    accent: crate::Accent::Emerald,
                    density: crate::Density::Compact,
                };
                crate::mutate_prefs_transactional(
                    &prefs_local,
                    &writer_local,
                    &dir_local,
                    |prefs| {
                        prefs.appearance = next_appearance;
                    },
                )
                .expect("local appearance save");
            }
            // Final deterministic local appearance target
            let final_appearance = crate::Appearance {
                theme: crate::Theme::Dark,
                accent: crate::Accent::Teal,
                density: crate::Density::Compact,
            };
            crate::mutate_prefs_transactional(&prefs_local, &writer_local, &dir_local, |prefs| {
                prefs.appearance = final_appearance;
            })
            .expect("final local appearance save");
            final_appearance
        });

        let adapter_autosync = Arc::clone(&adapter);
        let b_remote = Arc::clone(&start_barrier);
        let remote_autosync_thread = std::thread::spawn(move || {
            b_remote.wait();
            for _ in 0..8 {
                adapter_autosync
                    .apply(RemoteHostChange::AutoSync(true))
                    .expect("remote enable");
                adapter_autosync
                    .apply(RemoteHostChange::AutoSync(false))
                    .expect("remote disable");
            }
            adapter_autosync
                .apply(RemoteHostChange::AutoSync(false))
                .expect("final confirmed remote disable");
        });

        let adapter_startup = Arc::clone(&adapter);
        let b_startup = Arc::clone(&start_barrier);
        let remote_startup_thread = std::thread::spawn(move || {
            b_startup.wait();
            adapter_startup
                .apply(RemoteHostChange::Startup(true))
                .expect("remote startup enable");
        });

        let final_appearance = local_appearance_thread.join().expect("local thread");
        remote_autosync_thread.join().expect("remote autosync thread");
        remote_startup_thread.join().expect("remote startup thread");

        // Assert ZERO clobbering: BOTH memory and persisted JSON reflect all three confirmed updates.
        let in_memory = read_unpoisoned(&harness.prefs).clone();
        let on_disk = read_persisted_prefs(dir.path());

        assert!(!in_memory.automatic_clipboard_sync);
        assert!(!on_disk.automatic_clipboard_sync);
        assert_eq!(in_memory.appearance, final_appearance);
        assert_eq!(on_disk.appearance, final_appearance);
        assert!(in_memory.autostart);
        assert!(on_disk.autostart);
        assert_eq!(adapter.settings().auto_sync, Some(false));
        assert_eq!(harness.auto_sync.effective_enabled(), Some(false));
        assert_eq!(adapter.settings().startup_enabled, Some(true));
        assert_eq!(lock_unpoisoned(&harness.effective_os).launch_at_login, Some(true));

        // Verify failed disk write NEVER commits stale state to memory.
        let missing_dir = dir.path().join("does-not-exist");
        let err = crate::mutate_prefs_transactional(
            &harness.prefs,
            &harness.prefs_writer,
            &missing_dir,
            |prefs| {
                prefs.appearance = crate::Appearance {
                    theme: crate::Theme::Light,
                    accent: crate::Accent::Amber,
                    density: crate::Density::Comfortable,
                };
            },
        );
        assert!(err.is_err());
        assert_eq!(read_unpoisoned(&harness.prefs).appearance, final_appearance);
    }

    #[test]
    fn m4_snapshot_reports_none_on_failed_startup_registration_and_failed_rollback() {
        let dir = tempfile::tempdir().unwrap();
        let configured_hotkeys =
            HotkeyPrefs::for_preset(HotkeyPresetId::Standard, TargetPlatform::Windows);

        // 1. Startup hotkey registration partial failure -> any_registered=true, effective preset=None.
        let partial_report = Ok(HotkeyRegistrationReport {
            registered: vec![HotkeyAction::CopiedStack],
            failed: vec![(
                HotkeyAction::QuickShelf,
                "shortcut already taken by OS".into(),
            )],
        });
        let (any_reg, effective_partial) = evaluate_hotkey_registration_for_platform(
            &configured_hotkeys,
            TargetPlatform::Windows,
            &partial_report,
        );
        assert!(any_reg);
        assert_eq!(effective_partial, None);

        // Complete startup registration failure -> any_registered=false, effective preset=None.
        let (any_reg_err, effective_err) = evaluate_hotkey_registration_for_platform(
            &configured_hotkeys,
            TargetPlatform::Windows,
            &Err("backend error".into()),
        );
        assert!(!any_reg_err);
        assert_eq!(effective_err, None);

        // Snapshot MUST NOT overstate configured startup or hotkey preset when startup registration failed.
        let configured_prefs = DesktopPrefs {
            autostart: true,
            hotkey: configured_hotkeys.legacy_hotkey(),
            hotkeys: Some(configured_hotkeys.clone()),
            ..DesktopPrefs::default()
        };
        let backend = MockBackend::default();
        lock_unpoisoned(&backend.state).target_platform = TargetPlatform::Windows;
        let harness = make_adapter_harness(
            dir.path(),
            configured_prefs,
            backend.clone(),
            // Startup OS autostart probe unavailable (None) + startup hotkey registration failed (None)
            EffectiveOsSettings::new(None, effective_partial),
        );
        let initial_settings = harness.adapter.settings();
        assert_eq!(initial_settings.startup_enabled, None);
        assert_eq!(initial_settings.hotkey_preset, None);

        // Recovering via a clean preset switch updates effective preset accurately.
        harness
            .adapter
            .apply(RemoteHostChange::HotkeyPreset("stack_only".into()))
            .expect("stack_only registers cleanly");
        assert_eq!(
            harness.adapter.settings().hotkey_preset.as_deref(),
            Some("stack_only")
        );

        // 2. Failed hotkey preset change AND failed rollback -> effective preset becomes None!
        {
            let mut st = lock_unpoisoned(&backend.state);
            st.fail_hotkey_presets = vec![HotkeyPresetId::PlainTextPurist, HotkeyPresetId::StackOnly];
            st.fail_hotkey_partial = true;
        }
        assert!(matches!(
            harness
                .adapter
                .apply(RemoteHostChange::HotkeyPreset("plain_text_purist".into())),
            Err(RemoteHostError::Declined)
        ));
        assert_eq!(
            harness.adapter.settings().hotkey_preset,
            None,
            "failed hotkey rollback must surface None instead of advertising stale preset"
        );
        assert_eq!(
            read_unpoisoned(&harness.prefs).effective_hotkeys().preset,
            HotkeyPresetId::StackOnly
        );

        // 3. Failed startup persistence AND failed OS autostart rollback -> startup_enabled=None!
        let bad_dir = dir.path().join("missing-dir");
        let backend_startup = MockBackend::default();
        {
            // Apply(true) succeeds, then rollback apply(false) fails after disk persist fails.
            lock_unpoisoned(&backend_startup.state)
                .fail_autostart_values
                .push(false);
        }
        let startup_harness = make_adapter_harness(
            &bad_dir,
            DesktopPrefs {
                autostart: false,
                ..DesktopPrefs::default()
            },
            backend_startup.clone(),
            EffectiveOsSettings::new(Some(false), Some(HotkeyPresetId::Standard)),
        );
        assert!(matches!(
            startup_harness.adapter.apply(RemoteHostChange::Startup(true)),
            Err(RemoteHostError::Declined)
        ));
        assert_eq!(
            startup_harness.adapter.settings().startup_enabled,
            None,
            "failed startup rollback must surface None instead of advertising stale autostart=false"
        );
        assert!(!read_unpoisoned(&startup_harness.prefs).autostart);

        // 4. Failed auto-sync persistence AND failed watcher rollback -> auto_sync=None!
        let backend_sync = MockBackend::default();
        {
            // Watcher disable(false) succeeds, disk fails, rollback enable(true) fails!
            lock_unpoisoned(&backend_sync.state)
                .fail_auto_sync_values
                .push(true);
        }
        let sync_harness = make_adapter_harness(
            &bad_dir,
            DesktopPrefs {
                automatic_clipboard_sync: true,
                ..DesktopPrefs::default()
            },
            backend_sync.clone(),
            EffectiveOsSettings::new(Some(false), Some(HotkeyPresetId::Standard)),
        );
        assert!(matches!(
            sync_harness.adapter.apply(RemoteHostChange::AutoSync(false)),
            Err(RemoteHostError::Declined)
        ));
        assert_eq!(
            sync_harness.adapter.settings().auto_sync,
            None,
            "failed auto-sync rollback must surface None instead of advertising stale auto_sync=true"
        );
    }

    #[test]
    fn l1_remote_auto_sync_toggle_triggers_tray_refresh_and_updates_label_and_tooltip() {
        let dir = tempfile::tempdir().unwrap();
        let backend = MockBackend::default();
        let harness = make_adapter_harness(
            dir.path(),
            DesktopPrefs {
                setup_completed: true,
                capture_enabled: true,
                automatic_clipboard_sync: true,
                ..DesktopPrefs::default()
            },
            backend.clone(),
            EffectiveOsSettings::new(Some(false), Some(HotkeyPresetId::Standard)),
        );

        let (before_label, before_tooltip) =
            crate::format_tray_status_label(true, true, true, 2);
        assert!(before_label.contains("Connected · 2 peers online"));
        assert!(before_tooltip.contains("2 peers online"));

        // Remote disable triggers tray refresh so status text, tooltip, and checkmark update together.
        harness
            .adapter
            .apply(RemoteHostChange::AutoSync(false))
            .expect("remote disable");
        assert_eq!(lock_unpoisoned(&backend.state).tray_refresh_calls, 1);

        let p_after_disable = read_unpoisoned(&harness.prefs).clone();
        let (disabled_label, disabled_tooltip) = crate::format_tray_status_label(
            p_after_disable.setup_completed,
            p_after_disable.capture_enabled,
            p_after_disable.automatic_clipboard_sync,
            2,
        );
        assert!(disabled_label.contains("Manual sync"));
        assert!(disabled_tooltip.contains("Manual clipboard sync"));
        assert_ne!(disabled_label, before_label);
        assert_ne!(disabled_tooltip, before_tooltip);

        // Remote re-enable triggers tray refresh again.
        harness
            .adapter
            .apply(RemoteHostChange::AutoSync(true))
            .expect("remote re-enable");
        assert_eq!(lock_unpoisoned(&backend.state).tray_refresh_calls, 2);

        // Failed remote toggle must NOT trigger tray refresh.
        lock_unpoisoned(&backend.state).fail_auto_sync_watcher = true;
        assert!(matches!(
            harness.adapter.apply(RemoteHostChange::AutoSync(false)),
            Err(RemoteHostError::Declined)
        ));
        assert_eq!(lock_unpoisoned(&backend.state).tray_refresh_calls, 2);

        // Shutdown must prevent tray refresh notifications.
        lock_unpoisoned(&backend.state).fail_auto_sync_watcher = false;
        harness.shutting_down.store(true, Ordering::SeqCst);
        assert!(matches!(
            harness.adapter.apply(RemoteHostChange::AutoSync(false)),
            Err(RemoteHostError::UnsupportedOnPlatform)
        ));
        assert_eq!(lock_unpoisoned(&backend.state).tray_refresh_calls, 2);
    }

    #[test]
    fn me_customized_hotkey_bindings_do_not_advertise_canonical_preset() {
        let dir = tempfile::tempdir().unwrap();
        let platform = TargetPlatform::Windows;

        // 1. Canonical Standard preset with full clean registration advertises Some(Standard).
        let canonical_std = HotkeyPrefs::for_preset(HotkeyPresetId::Standard, platform);
        let ok_report = Ok(HotkeyRegistrationReport {
            registered: canonical_std.bindings().into_iter().map(|(a, _)| a).collect(),
            failed: Vec::new(),
        });
        let (any_ok, effective_ok) =
            evaluate_hotkey_registration_for_platform(&canonical_std, platform, &ok_report);
        assert!(any_ok);
        assert_eq!(effective_ok, Some(HotkeyPresetId::Standard));

        // 2. Customized bindings keeping `preset: Standard` (e.g. modified quick_shelf) MUST NOT
        //    advertise canonical `Standard` in evaluation or in `RemoteHostSettings` snapshots.
        let mut customized = canonical_std.clone();
        customized.quick_shelf = "Ctrl+Shift+K".into();
        let custom_report = Ok(HotkeyRegistrationReport {
            registered: customized.bindings().into_iter().map(|(a, _)| a).collect(),
            failed: Vec::new(),
        });
        let (any_custom, effective_custom) =
            evaluate_hotkey_registration_for_platform(&customized, platform, &custom_report);
        assert!(any_custom, "customized bindings are still registered");
        assert_eq!(
            effective_custom, None,
            "customized Standard bindings must NOT report canonical Some(Standard)"
        );

        let backend = MockBackend::default();
        lock_unpoisoned(&backend.state).target_platform = platform;
        let prefs = DesktopPrefs {
            hotkey: customized.legacy_hotkey(),
            hotkeys: Some(customized.clone()),
            ..DesktopPrefs::default()
        };
        // Even if EffectiveOsSettings were seeded with Some(Standard), settings() double-checks
        // canonical bindings and reports None instead of falsely advertising "standard".
        let harness = make_adapter_harness(
            dir.path(),
            prefs,
            backend.clone(),
            EffectiveOsSettings::new(Some(false), Some(HotkeyPresetId::Standard)),
        );
        assert_eq!(
            harness.adapter.settings().hotkey_preset,
            None,
            "host snapshot must NOT advertise customized bindings as canonical 'standard'"
        );

        // Switching explicitly to a canonical preset updates snapshot cleanly to that preset.
        harness
            .adapter
            .apply(RemoteHostChange::HotkeyPreset("plain_text_purist".into()))
            .expect("switch to canonical plain_text_purist");
        assert_eq!(
            harness.adapter.settings().hotkey_preset.as_deref(),
            Some("plain_text_purist")
        );

        // If a subsequent remote switch fails and rolls back to customized bindings,
        // effective_os.hotkey_preset stays None (not falsely Standard).
        let mut custom_stack = HotkeyPrefs::for_preset(HotkeyPresetId::StackOnly, platform);
        custom_stack.copied_stack = "Alt+Shift+C".into();
        let custom_prefs = DesktopPrefs {
            hotkey: custom_stack.legacy_hotkey(),
            hotkeys: Some(custom_stack),
            ..DesktopPrefs::default()
        };
        let backend2 = MockBackend::default();
        lock_unpoisoned(&backend2.state).target_platform = platform;
        lock_unpoisoned(&backend2.state).fail_hotkey_preset = Some(HotkeyPresetId::Standard);
        let harness2 = make_adapter_harness(
            dir.path(),
            custom_prefs,
            backend2,
            EffectiveOsSettings::new(Some(false), None),
        );
        assert!(matches!(
            harness2
                .adapter
                .apply(RemoteHostChange::HotkeyPreset("standard".into())),
            Err(RemoteHostError::Declined)
        ));
        assert!(harness2.hotkey_registered.load(Ordering::Relaxed));
        assert_eq!(harness2.adapter.settings().hotkey_preset, None);
    }
}
