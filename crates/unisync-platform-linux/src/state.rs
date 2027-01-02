//! Pure-Rust Linux clipboard self-write echo suppression, display detection,
//! and availability recovery state machine.
//!
//! Compiled across all platforms so feedback-loop, multi-type self-write suppression,
//! and recovery regressions run in unit tests without requiring X11/Wayland utilities.

use crate::{DisplayBackend, LinuxPlatformError};
use std::collections::VecDeque;
use std::ffi::OsStr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, TryLockError};
use std::time::{Duration, Instant};
use unisync_protocol::{
    ClipboardDownloadMode, ClipboardDownloadPolicy, HlcTimestamp, PasteRecord,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemotePastePolicyDecision {
    ApplyToClipboard,
    HistoryOnly { reason: &'static str },
}

impl RemotePastePolicyDecision {
    pub fn should_apply(self) -> bool {
        matches!(self, Self::ApplyToClipboard)
    }
}

/// Returns `true` when `record` carries a binary media/file attachment (as opposed to ordinary
/// text, link, rich text, or color).
pub fn is_attachment_record(record: &PasteRecord) -> bool {
    record.primary_type.is_media_or_file()
        || record
            .representations
            .iter()
            .any(|rep| rep.rep_type.is_media_or_file())
}

/// Computes the total attachment bytes for a copied clipboard record, or `None` for ordinary
/// text/link/rich-text/color items with no binary media/file attachments (even when large
/// text/HTML/RTF representations are spilled to `blob_ref`).
pub fn record_attachment_bytes(record: &PasteRecord) -> Option<u64> {
    if !is_attachment_record(record) {
        return None;
    }

    let mut total = 0u64;
    for rep in &record.representations {
        if rep.rep_type.is_media_or_file() {
            let rep_bytes = if let Some(bref) = &rep.blob_ref {
                let manifest_sum = bref
                    .file_manifest
                    .iter()
                    .filter(|entry| !entry.is_dir)
                    .fold(0u64, |acc, entry| acc.saturating_add(entry.size_bytes));
                bref.total_size_bytes.max(manifest_sum)
            } else {
                rep.inline_data
                    .as_ref()
                    .map(|bytes| bytes.len() as u64)
                    .unwrap_or(0)
                    .max(rep.size_bytes)
            };
            total = total.saturating_add(rep_bytes);
        }
    }

    Some(total.max(record.total_size_bytes))
}

/// Evaluates whether `record` may be automatically downloaded and applied to the Linux X11 or
/// Wayland clipboard under `policy` on this receiving device.
///
/// Replicated OTP items (`record.otp_info.is_some()`) are ALWAYS kept in history only here so
/// the generic native `RemotePaste` writer never bypasses the Desktop OTP worker's single
/// eligibility-checked path (`auto_copy`, `work_safe`, suppression, expiry, Paste Stack armed).
pub fn evaluate_remote_clipboard_policy(
    policy: ClipboardDownloadPolicy,
    record: &PasteRecord,
) -> RemotePastePolicyDecision {
    if record.otp_info.is_some() {
        return RemotePastePolicyDecision::HistoryOnly {
            reason: "otp_managed_by_desktop_worker",
        };
    }
    if !policy.is_valid() {
        return RemotePastePolicyDecision::HistoryOnly {
            reason: "policy_invalid",
        };
    }
    match record_attachment_bytes(record) {
        None => {
            if policy.allows_text() {
                RemotePastePolicyDecision::ApplyToClipboard
            } else {
                RemotePastePolicyDecision::HistoryOnly {
                    reason: "policy_off",
                }
            }
        }
        Some(attachment_bytes) => {
            if policy.allows_attachment(attachment_bytes) {
                RemotePastePolicyDecision::ApplyToClipboard
            } else if policy.mode == ClipboardDownloadMode::Off {
                RemotePastePolicyDecision::HistoryOnly {
                    reason: "policy_off",
                }
            } else if policy.mode == ClipboardDownloadMode::TextOnly {
                RemotePastePolicyDecision::HistoryOnly {
                    reason: "policy_text_only_forbids_attachments",
                }
            } else {
                RemotePastePolicyDecision::HistoryOnly {
                    reason: "policy_attachment_exceeds_size_limit",
                }
            }
        }
    }
}

/// Shared local-revision guard coordinating the Linux monitor loop and remote paste applier
/// across both Wayland and X11 fallback paths so remote pastes never clobber a newer local copy.
#[derive(Debug, Default, Clone)]
pub struct LinuxRemoteRevisionGuard {
    local_generation: u64,
    last_observed_hash: Option<[u8; 32]>,
    last_self_write_hashes: Vec<[u8; 32]>,
    latest_local_hlc: Option<HlcTimestamp>,
    last_applied_remote_hlc: Option<HlcTimestamp>,
    last_ignored_local_change_ms: Option<u64>,
}

impl LinuxRemoteRevisionGuard {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn local_generation(&self) -> u64 {
        self.local_generation
    }

    /// Seeds the initial clipboard fingerprint observed at monitor startup without marking a new
    /// local user copy generation.
    pub fn seed_initial_hash(&mut self, hash: [u8; 32]) {
        if self.last_observed_hash.is_none() {
            self.last_observed_hash = Some(hash);
        }
    }

    /// Records a genuine new local clipboard snapshot observed by the monitor or live probe.
    pub fn note_local_snapshot_observed(&mut self, hash: [u8; 32]) {
        if self.last_observed_hash != Some(hash) && !self.last_self_write_hashes.contains(&hash) {
            self.local_generation = self.local_generation.wrapping_add(1);
            self.last_observed_hash = Some(hash);
            self.last_self_write_hashes.clear();
        }
    }

    /// Records the HLC of a newly captured local clipboard item.
    pub fn note_local_capture(&mut self, hlc: HlcTimestamp) {
        if self.latest_local_hlc.is_none_or(|prev| hlc > prev) {
            self.latest_local_hlc = Some(hlc);
        }
    }

    /// Records a local clipboard change ignored by privacy policy (e.g. concealed password).
    pub fn note_ignored_local_change(&mut self, observed_at_ms: u64) {
        self.local_generation = self.local_generation.wrapping_add(1);
        self.last_self_write_hashes.clear();
        if self
            .last_ignored_local_change_ms
            .is_none_or(|prev| observed_at_ms > prev)
        {
            self.last_ignored_local_change_ms = Some(observed_at_ms);
        }
    }

    /// Records UniSync's own clipboard write so subsequent live probes recognize it as our own
    /// write rather than an unpolled local user copy.
    pub fn note_self_write(
        &mut self,
        hashes: Vec<[u8; 32]>,
        applied_remote_hlc: Option<HlcTimestamp>,
    ) {
        if let Some(&first) = hashes.first() {
            self.last_observed_hash = Some(first);
        }
        self.last_self_write_hashes = hashes;
        if let Some(hlc) = applied_remote_hlc {
            if self.last_applied_remote_hlc.is_none_or(|prev| hlc > prev) {
                self.last_applied_remote_hlc = Some(hlc);
            }
        }
    }

    fn is_unpolled_local_hash(&self, live_hash: [u8; 32]) -> bool {
        self.last_observed_hash.is_some_and(|known| known != live_hash)
            && !self.last_self_write_hashes.contains(&live_hash)
    }

    /// Pre-prepare check executed BEFORE collecting remote text or pulling remote blobs.
    pub fn can_accept_remote_paste(
        &mut self,
        live_clipboard_hash: Option<[u8; 32]>,
        record_hlc: HlcTimestamp,
    ) -> Result<u64, &'static str> {
        if let Some(live_hash) = live_clipboard_hash {
            if self.last_observed_hash.is_none() && self.last_self_write_hashes.is_empty() {
                self.last_observed_hash = Some(live_hash);
            } else if self.is_unpolled_local_hash(live_hash) {
                self.note_local_snapshot_observed(live_hash);
                return Err("newer_unpolled_local_clipboard_content");
            }
        }
        if self.latest_local_hlc.is_some_and(|local| local > record_hlc) {
            return Err("newer_local_paste_exists");
        }
        if self
            .last_ignored_local_change_ms
            .is_some_and(|ignored_ms| record_hlc.physical_ms < ignored_ms)
        {
            return Err("newer_ignored_local_clipboard_change");
        }
        if self
            .last_applied_remote_hlc
            .is_some_and(|applied| applied > record_hlc)
        {
            return Err("newer_remote_paste_already_applied");
        }
        Ok(self.local_generation)
    }

    /// Final guard executed right BEFORE destructive X11/Wayland clipboard writes.
    pub fn can_commit_remote_paste(
        &mut self,
        baseline_generation: u64,
        live_clipboard_hash: Option<[u8; 32]>,
        record_hlc: HlcTimestamp,
    ) -> Result<(), &'static str> {
        if self.local_generation != baseline_generation {
            return Err("local_clipboard_changed_before_write");
        }
        if let Some(live_hash) = live_clipboard_hash {
            if self.is_unpolled_local_hash(live_hash) {
                self.note_local_snapshot_observed(live_hash);
                return Err("newer_unpolled_local_clipboard_content");
            }
        }
        if self.latest_local_hlc.is_some_and(|local| local > record_hlc) {
            return Err("newer_local_paste_exists");
        }
        if self
            .last_ignored_local_change_ms
            .is_some_and(|ignored_ms| record_hlc.physical_ms < ignored_ms)
        {
            return Err("newer_ignored_local_clipboard_change");
        }
        if self
            .last_applied_remote_hlc
            .is_some_and(|applied| applied > record_hlc)
        {
            return Err("newer_remote_paste_already_applied");
        }
        Ok(())
    }
}

pub const NORMAL_POLL_INTERVAL: Duration = Duration::from_millis(250);
pub const MIN_RECOVERY_BACKOFF: Duration = Duration::from_millis(500);
pub const MAX_RECOVERY_BACKOFF: Duration = Duration::from_secs(5);
pub const WAYLAND_WATCH_MIN_RETRY_BACKOFF: Duration = Duration::from_secs(2);
pub const WAYLAND_WATCH_MAX_RETRY_BACKOFF: Duration = Duration::from_secs(30);
const MAX_SELF_WRITE_ENTRIES: usize = 16;
const SELF_WRITE_TTL: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
struct SelfWriteEntry {
    hashes: Vec<[u8; 32]>,
    generation: u64,
    recorded_at: Instant,
}

/// Tracks UniSync's recent outbound Linux clipboard writes (text, rich text, images, files) in a
/// bounded ring buffer so rapid back-to-back remote writes suppress all echoes without clobbering
/// each other and without permanently ignoring future manual copies of the same payload.
#[derive(Debug, Default)]
pub struct SelfWriteTracker {
    entries: VecDeque<SelfWriteEntry>,
    next_generation: u64,
}

impl SelfWriteTracker {
    pub fn new() -> Self {
        Self::default()
    }

    fn prune_expired(&mut self) {
        let now = Instant::now();
        while self
            .entries
            .front()
            .is_some_and(|e| now.saturating_duration_since(e.recorded_at) > SELF_WRITE_TTL)
        {
            self.entries.pop_front();
        }
    }

    /// Registers an outbound self-write for plain text BEFORE invoking the OS clipboard.
    pub fn begin_write(&mut self, text: &str) -> u64 {
        let hash = *blake3::hash(text.as_bytes()).as_bytes();
        self.begin_write_hashes(vec![hash])
    }

    /// Registers one or more equivalent payload fingerprints for an outbound self-write
    /// (e.g. primary image hash + transcoded PNG hash, or rich-text hash + plain fallback hash).
    pub fn begin_write_hashes(&mut self, hashes: Vec<[u8; 32]>) -> u64 {
        self.prune_expired();
        self.next_generation = self.next_generation.wrapping_add(1);
        let generation = self.next_generation;
        if self.entries.len() >= MAX_SELF_WRITE_ENTRIES {
            self.entries.pop_front();
        }
        self.entries.push_back(SelfWriteEntry {
            hashes,
            generation,
            recorded_at: Instant::now(),
        });
        generation
    }

    /// Reverts a registered self-write if the clipboard utility failed, leaving newer writes intact.
    pub fn abort_write(&mut self, generation: u64) {
        self.entries.retain(|e| e.generation != generation);
    }

    /// Clears the oldest matching self-write entry if it matches `hash`.
    pub fn clear_if_matches(&mut self, hash: &[u8; 32]) {
        self.prune_expired();
        if let Some(pos) = self.entries.iter().position(|e| e.hashes.contains(hash)) {
            self.entries.remove(pos);
        }
    }

    /// Checks whether `observed_hash` matches any recent outbound self-write.
    ///
    /// - If it matches entry `i`, consumes entries `0..=i` (preserving any *newer* concurrent
    ///   self-writes still in flight!) and returns `true` (suppress echo).
    /// - If it differs from every entry, clears stale entries (the user overwrote the clipboard)
    ///   and returns `false`.
    pub fn consume_or_clear_on_observed(&mut self, observed_hash: &[u8; 32]) -> bool {
        self.prune_expired();
        if let Some(pos) = self.entries.iter().position(|e| e.hashes.contains(observed_hash)) {
            self.entries.drain(..=pos);
            true
        } else {
            self.entries.clear();
            false
        }
    }
}

/// Escapes an executable path into a spec-compliant XDG Desktop Entry `Exec=` value with
/// `--minimized`, properly escaping `%` (`%%`), `\`, `"`, `` ` ``, and `$`.
pub fn escape_xdg_desktop_exec(exec_path: &str) -> String {
    let trimmed = exec_path.trim();
    let (base, already_minimized) = match trimmed.strip_suffix("--minimized") {
        Some(prefix) => (prefix.trim(), true),
        None => (trimmed, false),
    };
    let unquoted = base
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(base);

    let needs_quotes = unquoted.chars().any(|c| {
        c.is_whitespace()
            || matches!(
                c,
                '"' | '\'' | '\\' | '>' | '<' | '~' | '|' | '&' | ';' | '$' | '*' | '?' | '#' | '(' | ')' | '`'
            )
    });

    let mut escaped = String::with_capacity(unquoted.len() + 16);
    if needs_quotes {
        escaped.push('"');
    }
    for ch in unquoted.chars() {
        match ch {
            '%' => escaped.push_str("%%"),
            '\\' | '"' | '`' | '$' if needs_quotes => {
                escaped.push('\\');
                escaped.push(ch);
            }
            _ => escaped.push(ch),
        }
    }
    if needs_quotes {
        escaped.push('"');
    }
    if already_minimized || !escaped.ends_with("--minimized") {
        escaped.push_str(" --minimized");
    }
    escaped
}

/// Renders a Freedesktop-compliant XDG autostart `.desktop` entry for background tray startup.
///
/// Rejects empty paths or control characters (`\n`, `\r`, `\0`) so malformed paths can never
/// silently produce a broken or injected autostart file. Sets `Terminal=false`,
/// `StartupNotify=false`, `Hidden=false`, `X-GNOME-Autostart-enabled=true`, and
/// `X-KDE-autostart-after=panel` so tray registration succeeds reliably at login.
pub fn render_xdg_autostart_desktop_entry(exec_path: &str) -> Result<String, &'static str> {
    if exec_path.chars().any(|c| matches!(c, '\n' | '\r' | '\0')) {
        return Err("autostart exec_path must not contain control characters");
    }
    let trimmed = exec_path.trim();
    if trimmed.is_empty() {
        return Err("autostart exec_path must not be empty");
    }
    let exec_cmd = escape_xdg_desktop_exec(trimmed);
    Ok(format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=UniSync\n\
         Comment=Free E2EE Universal Clipboard\n\
         Exec={exec_cmd}\n\
         Terminal=false\n\
         StartupNotify=false\n\
         Hidden=false\n\
         X-GNOME-Autostart-enabled=true\n\
         X-KDE-autostart-after=panel\n"
    ))
}

/// Resolves the XDG autostart directory (`$XDG_CONFIG_HOME/autostart` or `$HOME/.config/autostart`),
/// failing cleanly instead of writing to a relative `./.config/autostart` when neither env var is set.
pub fn resolve_xdg_autostart_dir(
    xdg_config_home: Option<&OsStr>,
    home: Option<&OsStr>,
) -> Result<PathBuf, &'static str> {
    if let Some(xdg) = xdg_config_home.filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(xdg).join("autostart"));
    }
    if let Some(home) = home.filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(home).join(".config").join("autostart"));
    }
    Err("neither XDG_CONFIG_HOME nor HOME is set")
}

/// Returns `true` when running on Wayland with per-app exclusions configured (where Wayland's
/// `zwlr_data_control` protocol cannot expose clipboard owner PID/app attribution).
pub fn wayland_exclusion_blocks_capture(
    wayland_display: Option<&OsStr>,
    x11_display: Option<&OsStr>,
    excluded_app_ids: &[String],
    excluded_app_substrings: &[String],
) -> bool {
    detect_display_backend_from_env(wayland_display, x11_display) == Some(DisplayBackend::Wayland)
        && (!excluded_app_ids.is_empty() || !excluded_app_substrings.is_empty())
}

static GLOBAL_SELF_WRITE: OnceLock<Mutex<SelfWriteTracker>> = OnceLock::new();

pub fn global_self_write_tracker() -> &'static Mutex<SelfWriteTracker> {
    GLOBAL_SELF_WRITE.get_or_init(|| Mutex::new(SelfWriteTracker::new()))
}

pub fn begin_global_self_write(text: &str) -> u64 {
    global_self_write_tracker()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .begin_write(text)
}

pub fn begin_global_self_write_hashes(hashes: Vec<[u8; 32]>) -> u64 {
    global_self_write_tracker()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .begin_write_hashes(hashes)
}

pub fn abort_global_self_write(generation: u64) {
    global_self_write_tracker()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .abort_write(generation);
}

/// Detects the active Linux display backend from environment values, ignoring empty strings.
pub fn detect_display_backend_from_env(
    wayland_display: Option<&OsStr>,
    x11_display: Option<&OsStr>,
) -> Option<DisplayBackend> {
    if wayland_display.is_some_and(|v| !v.is_empty()) {
        Some(DisplayBackend::Wayland)
    } else if x11_display.is_some_and(|v| !v.is_empty()) {
        Some(DisplayBackend::X11)
    } else {
        None
    }
}

/// Resolves the effective clipboard backend, switching cleanly to XWayland (`DisplayBackend::X11`)
/// when the active Wayland compositor lacks `zwlr_data_control` / `ext-data-control` and an X11
/// `DISPLAY` is available (avoiding continuous failing `wl-paste` subprocess churn on GNOME Wayland).
pub fn effective_clipboard_backend(
    wayland_display: Option<&OsStr>,
    x11_display: Option<&OsStr>,
    wayland_data_control_unsupported: bool,
) -> Option<DisplayBackend> {
    let has_wayland = wayland_display.is_some_and(|v| !v.is_empty());
    let has_x11 = x11_display.is_some_and(|v| !v.is_empty());
    if has_wayland {
        if wayland_data_control_unsupported && has_x11 {
            Some(DisplayBackend::X11)
        } else {
            Some(DisplayBackend::Wayland)
        }
    } else if has_x11 {
        Some(DisplayBackend::X11)
    } else {
        None
    }
}

/// Returns `true` when a running `wl-paste --watch` child has proven healthy enough to reset
/// transient retry backoff — either by emitting at least one genuine change event on stdout OR
/// by staying alive for at least [`WAYLAND_WATCH_MIN_RETRY_BACKOFF`].
///
/// Synthetic startup ticks (`initial_pending`) or unconfirmed `baseline_needed` polls must never
/// reset backoff before `wl-paste --watch` finishes connecting to the Wayland compositor.
pub fn wayland_watch_proven_healthy(observed_real_event: bool, uptime: Duration) -> bool {
    observed_real_event || uptime >= WAYLAND_WATCH_MIN_RETRY_BACKOFF
}

/// Reason why a `wl-paste --watch` child process exited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaylandWatchExitKind {
    /// Compositor explicitly reported lack of `zwlr_data_control` / `ext-data-control`.
    CompositorUnsupported,
    /// Transient exit (compositor reload, session lock/unlock, missing binary, pipe EOF).
    Transient,
}

/// Bounded recovery controller for event-driven `wl-paste --watch` monitoring on Wayland.
///
/// - Permanently suppresses respawning `wl-paste --watch` for the current `WAYLAND_DISPLAY` ONLY
///   when the compositor explicitly reports missing data-control support (letting the monitor
///   switch immediately to XWayland `X11ChangeWatcher` when `DISPLAY` is available).
/// - Retries with bounded exponential cooldown (`2s -> 4s -> 8s -> 16s -> 30s`) after transient
///   exits so compositor reloads or session wakes recover event-driven watching automatically.
/// - Resets automatically whenever `WAYLAND_DISPLAY` changes.
#[derive(Debug, Clone, Default)]
pub struct WaylandWatchPolicy {
    unsupported_display: Option<String>,
    retry_after: Option<Instant>,
    transient_failures: u32,
}

impl WaylandWatchPolicy {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_compositor_unsupported(&self, wayland_display: Option<&str>) -> bool {
        let Some(current) = wayland_display.filter(|s| !s.is_empty()) else {
            return false;
        };
        self.unsupported_display.as_deref() == Some(current)
    }

    pub fn can_start(&mut self, wayland_display: Option<&str>, now: Instant) -> bool {
        let current = wayland_display.filter(|s| !s.is_empty());
        if self.unsupported_display.as_deref() != current && self.unsupported_display.is_some() {
            self.unsupported_display = None;
            self.retry_after = None;
            self.transient_failures = 0;
        }
        if self.is_compositor_unsupported(current) {
            return false;
        }
        if self.retry_after.is_some_and(|deadline| now < deadline) {
            return false;
        }
        true
    }

    pub fn record_healthy_event(&mut self) {
        self.transient_failures = 0;
        self.retry_after = None;
    }

    pub fn record_exit(
        &mut self,
        wayland_display: Option<&str>,
        kind: WaylandWatchExitKind,
        now: Instant,
    ) -> Option<Duration> {
        match kind {
            WaylandWatchExitKind::CompositorUnsupported => {
                self.unsupported_display = wayland_display
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                self.retry_after = None;
                self.transient_failures = 0;
                None
            }
            WaylandWatchExitKind::Transient => {
                self.transient_failures = self.transient_failures.saturating_add(1);
                let shift = self.transient_failures.saturating_sub(1).min(4);
                let delay_secs = WAYLAND_WATCH_MIN_RETRY_BACKOFF
                    .as_secs()
                    .saturating_mul(1u64 << shift)
                    .min(WAYLAND_WATCH_MAX_RETRY_BACKOFF.as_secs());
                let delay = Duration::from_secs(delay_secs);
                self.retry_after = Some(now + delay);
                Some(delay)
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinuxPollDecision {
    /// Genuine new user copy -> dispatch to `UniSyncEngine::capture_local_text`.
    Capture {
        text: String,
        recovered: bool,
        next_delay: Duration,
    },
    /// Matches UniSync's own recent write -> suppress echo loop.
    SuppressedSelfWrite {
        recovered: bool,
        next_delay: Duration,
    },
    /// Unchanged content or empty/ignored clipboard while backend is healthy.
    Skip {
        recovered: bool,
        next_delay: Duration,
    },
    /// Clipboard backend or display server is temporarily unavailable -> back off and keep polling.
    Unavailable {
        newly_unavailable: bool,
        next_delay: Duration,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinuxSnapshotPollDecision<T> {
    Capture {
        payload: T,
        recovered: bool,
        next_delay: Duration,
    },
    SuppressedSelfWrite {
        recovered: bool,
        next_delay: Duration,
    },
    Skip {
        recovered: bool,
        next_delay: Duration,
    },
    Unavailable {
        newly_unavailable: bool,
        next_delay: Duration,
    },
}

/// Stateful poll controller handling deduplication, multi-type self-write echo suppression, and
/// bounded-backoff availability recovery.
#[derive(Debug, Clone)]
pub struct LinuxMonitorState {
    last_hash: Option<[u8; 32]>,
    available: bool,
    consecutive_errors: u32,
}

impl Default for LinuxMonitorState {
    fn default() -> Self {
        Self::new()
    }
}

impl LinuxMonitorState {
    pub fn new() -> Self {
        Self {
            last_hash: None,
            available: true,
            consecutive_errors: 0,
        }
    }

    pub fn is_available(&self) -> bool {
        self.available
    }

    pub fn on_poll_result(
        &mut self,
        result: Result<Option<String>, &str>,
        tracker: &mut SelfWriteTracker,
    ) -> LinuxPollDecision {
        let mapped = result.map(|opt| {
            opt.map(|text| {
                let hash = *blake3::hash(text.as_bytes()).as_bytes();
                (text, hash)
            })
        });
        match self.on_snapshot_poll_result(mapped, tracker) {
            LinuxSnapshotPollDecision::Capture {
                payload,
                recovered,
                next_delay,
            } => LinuxPollDecision::Capture {
                text: payload,
                recovered,
                next_delay,
            },
            LinuxSnapshotPollDecision::SuppressedSelfWrite {
                recovered,
                next_delay,
            } => LinuxPollDecision::SuppressedSelfWrite {
                recovered,
                next_delay,
            },
            LinuxSnapshotPollDecision::Skip {
                recovered,
                next_delay,
            } => LinuxPollDecision::Skip {
                recovered,
                next_delay,
            },
            LinuxSnapshotPollDecision::Unavailable {
                newly_unavailable,
                next_delay,
            } => LinuxPollDecision::Unavailable {
                newly_unavailable,
                next_delay,
            },
        }
    }

    pub fn on_snapshot_poll_result<T>(
        &mut self,
        result: Result<Option<(T, [u8; 32])>, &str>,
        tracker: &mut SelfWriteTracker,
    ) -> LinuxSnapshotPollDecision<T> {
        match result {
            Ok(Some((payload, hash))) => {
                let recovered = !self.available;
                self.available = true;
                self.consecutive_errors = 0;

                if self.last_hash == Some(hash) {
                    tracker.clear_if_matches(&hash);
                    return LinuxSnapshotPollDecision::Skip {
                        recovered,
                        next_delay: NORMAL_POLL_INTERVAL,
                    };
                }

                if tracker.consume_or_clear_on_observed(&hash) {
                    self.last_hash = Some(hash);
                    return LinuxSnapshotPollDecision::SuppressedSelfWrite {
                        recovered,
                        next_delay: NORMAL_POLL_INTERVAL,
                    };
                }

                self.last_hash = Some(hash);
                LinuxSnapshotPollDecision::Capture {
                    payload,
                    recovered,
                    next_delay: NORMAL_POLL_INTERVAL,
                }
            }
            Ok(None) => {
                let recovered = !self.available;
                self.available = true;
                self.consecutive_errors = 0;
                LinuxSnapshotPollDecision::Skip {
                    recovered,
                    next_delay: NORMAL_POLL_INTERVAL,
                }
            }
            Err(_) => {
                let newly_unavailable = self.available;
                self.available = false;
                self.consecutive_errors = self.consecutive_errors.saturating_add(1);
                let shift = self.consecutive_errors.saturating_sub(1).min(4);
                let backoff_ms = (MIN_RECOVERY_BACKOFF.as_millis() as u64)
                    .saturating_mul(1u64 << shift)
                    .min(MAX_RECOVERY_BACKOFF.as_millis() as u64);
                LinuxSnapshotPollDecision::Unavailable {
                    newly_unavailable,
                    next_delay: Duration::from_millis(backoff_ms),
                }
            }
        }
    }
}

/// Monotonic generation fence coordinating X11 selection-owner thread lifecycles.
///
/// Guarantees that whenever an X11 owner handle is invalidated (e.g., after the 3s ownership
/// ack timeout, wake failure, or a `DISPLAY` switch), the superseded owner thread is both
/// explicitly cancelled and fenced off by a newer generation BEFORE its cached handle is
/// dropped, so a delayed old owner thread can never reclaim `CLIPBOARD` ownership after timeout.
#[derive(Debug, Default)]
pub struct X11OwnerGenerationFence {
    active_generation: AtomicU64,
}

/// Per-owner-thread cancellation and generation token bound to an [`X11OwnerGenerationFence`].
#[derive(Debug)]
pub struct X11OwnerToken {
    fence: Arc<X11OwnerGenerationFence>,
    generation: u64,
    cancelled: AtomicBool,
}

impl X11OwnerGenerationFence {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            active_generation: AtomicU64::new(0),
        })
    }

    /// Issues a strictly monotonic generation token, immediately superseding any prior owner.
    pub fn issue(self: &Arc<Self>) -> Arc<X11OwnerToken> {
        let mut generation = self.active_generation.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        if generation == 0 {
            generation = self.active_generation.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        }
        Arc::new(X11OwnerToken {
            fence: Arc::clone(self),
            generation,
            cancelled: AtomicBool::new(false),
        })
    }

    /// Returns the latest issued or invalidated generation value.
    pub fn current_generation(&self) -> u64 {
        self.active_generation.load(Ordering::Acquire)
    }

    /// Returns `true` iff `generation` is still the sole active generation.
    pub fn is_current(&self, generation: u64) -> bool {
        generation != 0 && self.active_generation.load(Ordering::Acquire) == generation
    }

    /// Advances the fence past `generation` only if it is still current, immediately fencing
    /// off a timed-out/invalidated owner without disturbing any newer replacement owner.
    fn invalidate_generation(&self, generation: u64) {
        if generation == 0 {
            return;
        }
        let next = match generation.wrapping_add(1) {
            0 => 1,
            v => v,
        };
        let _ = self.active_generation.compare_exchange(
            generation,
            next,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }
}

impl X11OwnerToken {
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Explicitly cancels this owner token and advances the generation fence so it can never
    /// pass [`Self::can_claim_selection`] again, even before a replacement owner starts.
    /// Idempotent and thread-safe; a late cancel never disturbs a newer owner's generation.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.fence.invalidate_generation(self.generation);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    /// Returns `true` iff this owner has neither been cancelled nor superseded by a newer
    /// generation. Checked by the X11 owner thread before claiming `CLIPBOARD` ownership.
    pub fn can_claim_selection(&self) -> bool {
        !self.is_cancelled() && self.fence.is_current(self.generation)
    }

    /// Returns `true` iff both this owner token AND the pending write command are still active.
    pub fn can_execute_write(&self, command_cancelled: &AtomicBool) -> bool {
        self.can_claim_selection() && !command_cancelled.load(Ordering::Acquire)
    }
}

/// Lock-free-cancellable command queue coordinating X11 selection-owner commands and timeouts.
///
/// Prevents timeout-cancellation deadlocks by ensuring:
/// 1. [`Self::pop_next`] acquires the queue mutex ONLY to pop the front item and drops the
///    `MutexGuard` BEFORE returning, so the worker loop NEVER holds the queue mutex across
///    blocking X11 I/O.
/// 2. [`Self::cancel_and_drain`] marks cancellation lock-free (`SeqCst` atomic +
///    [`X11OwnerToken::cancel`]) FIRST and drains opportunistically via `try_lock`, so timeout
///    cancellation can NEVER block on a stalled worker or contended queue mutex.
/// 3. [`Self::enqueue_or_cancel`] re-checks cancellation after dropping the queue lock so a
///    concurrent `cancel_and_drain` that saw `WouldBlock` never strands a queued command.
#[derive(Debug)]
pub struct X11CommandQueue<T> {
    pending: Mutex<VecDeque<T>>,
    token: Arc<X11OwnerToken>,
    cancelled: AtomicBool,
}

impl<T> X11CommandQueue<T> {
    pub fn new(token: Arc<X11OwnerToken>) -> Self {
        Self {
            pending: Mutex::new(VecDeque::new()),
            token,
            cancelled: AtomicBool::new(false),
        }
    }

    pub fn token(&self) -> &Arc<X11OwnerToken> {
        &self.token
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst) || !self.token.can_claim_selection()
    }

    /// Enqueues `item` if the queue is still active, otherwise passes it to `on_cancelled`
    /// and returns `false`.
    pub fn enqueue_or_cancel(&self, item: T, mut on_cancelled: impl FnMut(T)) -> bool {
        if self.is_cancelled() {
            on_cancelled(item);
            return false;
        }
        {
            let mut guard = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            if self.is_cancelled() {
                drop(guard);
                on_cancelled(item);
                return false;
            }
            guard.push_back(item);
        }
        // Close the race window where `cancel_and_drain` ran while `guard` was held and saw
        // `WouldBlock`: our `SeqCst` load is guaranteed to observe the `SeqCst` cancel store.
        if self.is_cancelled() {
            for drained in self.try_drain() {
                on_cancelled(drained);
            }
            return false;
        }
        true
    }

    /// Pops the next queued command inside a tight lock scope so the `MutexGuard` is ALWAYS
    /// dropped BEFORE the worker executes any blocking X11 I/O.
    pub fn pop_next(&self) -> Option<T> {
        let mut guard = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        guard.pop_front()
    }

    /// Signals cancellation strictly lock-free (`SeqCst` atomic + `X11OwnerToken::cancel`)
    /// without touching the queue mutex at all.
    pub fn cancel_lock_free(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.token.cancel();
    }

    /// Signals cancellation lock-free and opportunistically drains any queued items without
    /// blocking on the queue mutex.
    pub fn cancel_and_drain(&self) -> Vec<T> {
        self.cancel_lock_free();
        self.try_drain()
    }

    /// Drains any currently queued items without blocking if the queue mutex is momentarily held.
    pub fn try_drain(&self) -> Vec<T> {
        match self.pending.try_lock() {
            Ok(mut guard) => guard.drain(..).collect(),
            Err(TryLockError::Poisoned(err)) => err.into_inner().drain(..).collect(),
            Err(TryLockError::WouldBlock) => Vec::new(),
        }
    }
}

/// Signal kind drained by the dedicated X11 wake worker thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum X11WakeKind {
    Write,
    Cancel,
}

#[derive(Debug, Default)]
struct X11WakeMailboxState {
    pending_write: bool,
    cancelled: bool,
}

/// Non-blocking coalescing wake mailbox decoupling X11 callers from potentially backpressured
/// `wake_conn` socket writes/flushes during both command dispatch and timeout cancellation.
///
/// The dedicated wake thread drops the internal lock BEFORE performing X11 I/O, so neither
/// `signal_write()` nor `signal_cancel()` can ever stall on an unwritable X11 wake socket.
#[derive(Debug, Default)]
pub struct X11WakeMailbox {
    state: Mutex<X11WakeMailboxState>,
    cv: Condvar,
}

impl X11WakeMailbox {
    pub fn new() -> Self {
        Self::default()
    }

    /// Requests a write wake without performing any blocking I/O. Returns `false` if already
    /// cancelled.
    pub fn signal_write(&self) -> bool {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.cancelled {
            return false;
        }
        st.pending_write = true;
        self.cv.notify_one();
        true
    }

    /// Signals terminal cancellation without performing any blocking I/O.
    pub fn signal_cancel(&self) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.cancelled = true;
        st.pending_write = false;
        self.cv.notify_all();
    }

    /// Blocks the dedicated wake worker until either a write wake or terminal cancel arrives.
    pub fn wait_next(&self) -> X11WakeKind {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if st.cancelled {
                return X11WakeKind::Cancel;
            }
            if st.pending_write {
                st.pending_write = false;
                return X11WakeKind::Write;
            }
            st = self.cv.wait(st).unwrap_or_else(|e| e.into_inner());
        }
    }
}

/// Program invoked to clear the Wayland clipboard (`wl-copy --clear`).
pub const WAYLAND_CLEAR_PROGRAM: &str = "wl-copy";
/// Arguments passed to `wl-copy` to clear the Wayland clipboard.
pub const WAYLAND_CLEAR_ARGS: &[&str] = &["--clear"];

/// Pure matching helper mirroring Windows/macOS OTP clipboard-clear semantics:
/// trims surrounding whitespace and never matches an empty expected value or empty clipboard.
pub fn clipboard_text_matches_expected(current: Option<&str>, expected: &str) -> bool {
    let expected = expected.trim();
    if expected.is_empty() {
        return false;
    }
    current.is_some_and(|text| {
        let trimmed = text.trim();
        !trimmed.is_empty() && trimmed == expected
    })
}

/// Injectable backend seam for verifying and clearing the active Linux clipboard (`Wayland` or
/// `X11`), enabling deterministic cross-platform unit tests on Windows, macOS, and Linux.
pub trait LinuxClipboardClearBackend {
    fn active_backend(&self) -> DisplayBackend;
    fn has_x11_fallback(&self) -> bool;
    fn read_wayland_text(&mut self) -> Result<Option<String>, LinuxPlatformError>;
    fn clear_wayland_clipboard(
        &mut self,
        program: &str,
        args: &[&str],
    ) -> Result<(), LinuxPlatformError>;
    fn mark_wayland_unsupported(&mut self);
    fn read_x11_text(&mut self) -> Result<Option<String>, LinuxPlatformError>;
    fn clear_x11_clipboard(&mut self) -> Result<(), LinuxPlatformError>;
    /// Atomic match-and-clear hook for X11 so live backends can re-verify clipboard text and
    /// ICCCM ownership timestamp inside the selection-owner thread before clearing.
    fn clear_x11_clipboard_if_matches(
        &mut self,
        expected: &str,
    ) -> Result<bool, LinuxPlatformError> {
        let current = self.read_x11_text()?;
        if !clipboard_text_matches_expected(current.as_deref(), expected) {
            return Ok(false);
        }
        self.clear_x11_clipboard()?;
        Ok(true)
    }
}

fn clear_x11_if_matches<B: LinuxClipboardClearBackend>(
    expected: &str,
    backend: &mut B,
) -> Result<bool, LinuxPlatformError> {
    backend.clear_x11_clipboard_if_matches(expected)
}

/// Reads the active Linux clipboard (Wayland with automatic XWayland fallback, or X11) and
/// clears it ONLY when its trimmed plain-text content matches `expected.trim()`.
///
/// Returns `Ok(true)` if the clipboard matched and was cleared, or `Ok(false)` if `expected`
/// was empty, the clipboard was empty/non-text, or the clipboard held different text.
pub fn clear_clipboard_if_matches_with<B: LinuxClipboardClearBackend>(
    expected: &str,
    backend: &mut B,
) -> Result<bool, LinuxPlatformError> {
    if expected.trim().is_empty() {
        return Ok(false);
    }

    match backend.active_backend() {
        DisplayBackend::Wayland => match backend.read_wayland_text() {
            Ok(current) => {
                if !clipboard_text_matches_expected(current.as_deref(), expected) {
                    return Ok(false);
                }
                match backend.clear_wayland_clipboard(WAYLAND_CLEAR_PROGRAM, WAYLAND_CLEAR_ARGS) {
                    Ok(()) => Ok(true),
                    Err(LinuxPlatformError::CompositorUnsupported(msg)) => {
                        backend.mark_wayland_unsupported();
                        if backend.has_x11_fallback() {
                            clear_x11_if_matches(expected, backend)
                        } else {
                            Err(LinuxPlatformError::CompositorUnsupported(msg))
                        }
                    }
                    Err(LinuxPlatformError::NoClipboardBackend) if backend.has_x11_fallback() => {
                        clear_x11_if_matches(expected, backend)
                    }
                    Err(err) => Err(err),
                }
            }
            Err(LinuxPlatformError::CompositorUnsupported(msg)) => {
                backend.mark_wayland_unsupported();
                if backend.has_x11_fallback() {
                    clear_x11_if_matches(expected, backend)
                } else {
                    Err(LinuxPlatformError::CompositorUnsupported(msg))
                }
            }
            Err(LinuxPlatformError::NoClipboardBackend) if backend.has_x11_fallback() => {
                clear_x11_if_matches(expected, backend)
            }
            Err(err) => Err(err),
        },
        DisplayBackend::X11 => clear_x11_if_matches(expected, backend),
    }
}

/// Classifies non-zero stderr output from `wl-paste` / `wl-copy` / `xclip` / `xsel` into
/// empty/non-matching clipboard, unsupported Wayland data-control protocol, or display-server /
/// backend unavailability.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendFailureKind {
    EmptyOrUnsupportedType,
    CompositorUnsupported,
    DisplayOrBackendUnavailable,
}

fn is_compositor_unsupported_stderr(stderr: &str) -> bool {
    // Normalize curly apostrophes and ASCII case so upstream `wl-clipboard` 2.2.1 & 2.3.0
    // diagnostics (e.g. "Compositor doesn't support the wlr-data-control protocol",
    // "The compositor does not seem to support the data-control protocol", and
    // "ext-data-control" variants) match reliably.
    let normalized = stderr.replace('\u{2019}', "'").to_ascii_lowercase();

    let mentions_data_control = normalized.contains("data-control")
        || normalized.contains("data_control")
        || normalized.contains("data control");

    let indicates_unsupported = normalized.contains("doesn't support")
        || normalized.contains("does not support")
        || normalized.contains("doesn't seem to support")
        || normalized.contains("does not seem to support")
        || normalized.contains("requires a compositor that supports")
        || normalized.contains("built without support for")
        || normalized.contains("without support for")
        || normalized.contains("not supported")
        || normalized.contains("unsupported")
        || normalized.contains("no data control")
        || normalized.contains("no data-control")
        || normalized.contains("no data_control")
        || normalized.contains("missing protocol")
        || normalized.contains("missing required protocol")
        || normalized.contains("protocol not found")
        || normalized.contains("protocol is not available");

    if mentions_data_control && indicates_unsupported {
        return true;
    }

    let mentions_primary_only =
        normalized.contains("primary-selection") || normalized.contains("primary selection");
    !mentions_primary_only
        && (normalized.contains("compositor doesn't support")
            || normalized.contains("compositor does not support")
            || normalized.contains("compositor doesn't seem to support")
            || normalized.contains("compositor does not seem to support")
            || normalized.contains("watch mode requires a compositor that supports")
            || normalized.contains("wl-clipboard was built without support for"))
        && normalized.contains("protocol")
}

pub fn classify_backend_stderr(stderr: &str) -> BackendFailureKind {
    if is_compositor_unsupported_stderr(stderr) {
        return BackendFailureKind::CompositorUnsupported;
    }

    let lower = stderr.replace('\u{2019}', "'").to_ascii_lowercase();
    if lower.contains("can't open display")
        || lower.contains("cannot open display")
        || lower.contains("failed to connect to a wayland display")
        || lower.contains("failed to connect to a wayland server")
        || lower.contains("wayland display connection lost")
        || lower.contains("wayland connection broke")
        || lower.contains("wayland connection experienced a fatal error")
        || lower.contains("wayland_display")
        || lower.contains("xdg_runtime_dir")
        || lower.contains("no protocol specified")
        || lower.contains("authorization required")
        || lower.contains("unable to connect")
        || lower.contains("connection refused")
        || lower.contains("broken pipe")
        || lower.contains("connection reset by peer")
    {
        BackendFailureKind::DisplayOrBackendUnavailable
    } else {
        BackendFailureKind::EmptyOrUnsupportedType
    }
}

/// Maps `wl-paste --watch` exit stderr into [`WaylandWatchExitKind`].
///
/// Only explicit missing data-control protocol diagnostics latch `CompositorUnsupported`;
/// transient disconnects, broken pipes, compositor restarts, and empty stderr remain `Transient`.
pub fn classify_wayland_watch_stderr(stderr: &str) -> WaylandWatchExitKind {
    match classify_backend_stderr(stderr) {
        BackendFailureKind::CompositorUnsupported => WaylandWatchExitKind::CompositorUnsupported,
        BackendFailureKind::DisplayOrBackendUnavailable
        | BackendFailureKind::EmptyOrUnsupportedType => WaylandWatchExitKind::Transient,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::{fingerprint_files, fingerprint_image};
    use std::path::PathBuf;

    #[test]
    fn suppresses_self_write_feedback_loop_while_allowing_later_manual_recopy() {
        let mut monitor = LinuxMonitorState::new();
        let mut tracker = SelfWriteTracker::new();

        // 1. User copies "alpha" -> captured
        assert_eq!(
            monitor.on_poll_result(Ok(Some("alpha".into())), &mut tracker),
            LinuxPollDecision::Capture {
                text: "alpha".into(),
                recovered: false,
                next_delay: NORMAL_POLL_INTERVAL,
            }
        );

        // 2. UniSync writes remote paste "beta" -> monitor observes "beta" -> suppressed!
        let _gen = tracker.begin_write("beta");
        assert_eq!(
            monitor.on_poll_result(Ok(Some("beta".into())), &mut tracker),
            LinuxPollDecision::SuppressedSelfWrite {
                recovered: false,
                next_delay: NORMAL_POLL_INTERVAL,
            }
        );

        // 3. Subsequent ticks still seeing "beta" stay skipped
        assert_eq!(
            monitor.on_poll_result(Ok(Some("beta".into())), &mut tracker),
            LinuxPollDecision::Skip {
                recovered: false,
                next_delay: NORMAL_POLL_INTERVAL,
            }
        );

        // 4. User copies "gamma" -> captured
        assert_eq!(
            monitor.on_poll_result(Ok(Some("gamma".into())), &mut tracker),
            LinuxPollDecision::Capture {
                text: "gamma".into(),
                recovered: false,
                next_delay: NORMAL_POLL_INTERVAL,
            }
        );

        // 5. User manually copies "beta" again later -> MUST be captured (not permanently suppressed!)
        assert_eq!(
            monitor.on_poll_result(Ok(Some("beta".into())), &mut tracker),
            LinuxPollDecision::Capture {
                text: "beta".into(),
                recovered: false,
                next_delay: NORMAL_POLL_INTERVAL,
            }
        );
    }

    #[test]
    fn suppresses_multiformat_image_and_file_self_writes_without_blocking_later_recopy() {
        let mut monitor = LinuxMonitorState::new();
        let mut tracker = SelfWriteTracker::new();

        let img_orig = fingerprint_image(b"jpeg-bytes");
        let img_png = fingerprint_image(b"png-bytes");
        let _g = tracker.begin_write_hashes(vec![img_orig, img_png]);

        // Monitor observes transcoded PNG hash -> suppressed!
        assert_eq!(
            monitor.on_snapshot_poll_result(Ok(Some(("img", img_png))), &mut tracker),
            LinuxSnapshotPollDecision::SuppressedSelfWrite {
                recovered: false,
                next_delay: NORMAL_POLL_INTERVAL,
            }
        );

        // File self-write suppressed
        let file_hash = fingerprint_files(&[PathBuf::from("/tmp/README.md")]);
        let _gf = tracker.begin_write_hashes(vec![file_hash]);
        assert_eq!(
            monitor.on_snapshot_poll_result(Ok(Some(("file", file_hash))), &mut tracker),
            LinuxSnapshotPollDecision::SuppressedSelfWrite {
                recovered: false,
                next_delay: NORMAL_POLL_INTERVAL,
            }
        );

        // Later manual copy of the original image -> captured!
        assert_eq!(
            monitor.on_snapshot_poll_result(Ok(Some(("img", img_orig))), &mut tracker),
            LinuxSnapshotPollDecision::Capture {
                payload: "img",
                recovered: false,
                next_delay: NORMAL_POLL_INTERVAL,
            }
        );
    }

    #[test]
    fn aborted_write_does_not_suppress_real_user_copy_and_generation_prevents_stale_abort() {
        let mut monitor = LinuxMonitorState::new();
        let mut tracker = SelfWriteTracker::new();

        let g1 = tracker.begin_write("failed-write");
        tracker.abort_write(g1);
        assert_eq!(
            monitor.on_poll_result(Ok(Some("failed-write".into())), &mut tracker),
            LinuxPollDecision::Capture {
                text: "failed-write".into(),
                recovered: false,
                next_delay: NORMAL_POLL_INTERVAL,
            }
        );

        // Overlapping writes: aborting g2 after g3 started must NOT clear g3
        let g2 = tracker.begin_write("first");
        let _g3 = tracker.begin_write("second");
        tracker.abort_write(g2);
        assert_eq!(
            monitor.on_poll_result(Ok(Some("second".into())), &mut tracker),
            LinuxPollDecision::SuppressedSelfWrite {
                recovered: false,
                next_delay: NORMAL_POLL_INTERVAL,
            }
        );
    }

    #[test]
    fn recovers_automatically_from_backend_unavailability_with_bounded_backoff() {
        let mut monitor = LinuxMonitorState::new();
        let mut tracker = SelfWriteTracker::new();

        assert_eq!(
            monitor.on_poll_result(Err("no backend"), &mut tracker),
            LinuxPollDecision::Unavailable {
                newly_unavailable: true,
                next_delay: Duration::from_millis(500),
            }
        );
        assert!(!monitor.is_available());

        let expected = [1000, 2000, 4000, 5000, 5000];
        for ms in expected {
            assert_eq!(
                monitor.on_poll_result(Err("still unavailable"), &mut tracker),
                LinuxPollDecision::Unavailable {
                    newly_unavailable: false,
                    next_delay: Duration::from_millis(ms),
                }
            );
        }

        assert_eq!(
            monitor.on_poll_result(Ok(Some("recovered text".into())), &mut tracker),
            LinuxPollDecision::Capture {
                text: "recovered text".into(),
                recovered: true,
                next_delay: NORMAL_POLL_INTERVAL,
            }
        );
        assert!(monitor.is_available());

        assert_eq!(
            monitor.on_poll_result(Err("transient display restart"), &mut tracker),
            LinuxPollDecision::Unavailable {
                newly_unavailable: true,
                next_delay: Duration::from_millis(500),
            }
        );
        assert_eq!(
            monitor.on_poll_result(Ok(None), &mut tracker),
            LinuxPollDecision::Skip {
                recovered: true,
                next_delay: NORMAL_POLL_INTERVAL,
            }
        );
        assert!(monitor.is_available());
    }

    #[test]
    fn classifies_display_errors_vs_normal_empty_clipboard_and_empty_env_vars() {
        assert_eq!(
            classify_backend_stderr("Error: Can't open display: :0"),
            BackendFailureKind::DisplayOrBackendUnavailable
        );
        assert_eq!(
            classify_backend_stderr("Failed to connect to a Wayland display"),
            BackendFailureKind::DisplayOrBackendUnavailable
        );
        assert_eq!(
            classify_backend_stderr("Compositor does not support the data-control protocol"),
            BackendFailureKind::CompositorUnsupported
        );
        assert_eq!(
            classify_backend_stderr("Nothing is copied"),
            BackendFailureKind::EmptyOrUnsupportedType
        );
        assert_eq!(
            classify_backend_stderr("Error: target STRING not available"),
            BackendFailureKind::EmptyOrUnsupportedType
        );

        // Empty WAYLAND_DISPLAY="" must NOT falsely select Wayland when DISPLAY=":99" is set!
        assert_eq!(
            detect_display_backend_from_env(Some(OsStr::new("")), Some(OsStr::new(":99"))),
            Some(DisplayBackend::X11)
        );
        assert_eq!(
            detect_display_backend_from_env(Some(OsStr::new("wayland-1")), Some(OsStr::new(":0"))),
            Some(DisplayBackend::Wayland)
        );
        assert_eq!(
            detect_display_backend_from_env(Some(OsStr::new("")), Some(OsStr::new(""))),
            None
        );
    }

    #[test]
    fn linux_remote_policy_and_revision_guard_enforce_limits_and_preserve_newer_local_copy() {
        use unisync_protocol::{
            BlobRef, DeviceId, FileEntry, PasteRepresentation, PasteType, PlatformKind,
        };
        use uuid::Uuid;

        const MIB: u64 = 1024 * 1024;
        let off = ClipboardDownloadPolicy {
            mode: ClipboardDownloadMode::Off,
            limit_bytes: 0,
        };
        let text_only = ClipboardDownloadPolicy {
            mode: ClipboardDownloadMode::TextOnly,
            limit_bytes: 0,
        };
        let linux_default = ClipboardDownloadPolicy::for_platform(PlatformKind::Linux);
        assert_eq!(
            linux_default,
            ClipboardDownloadPolicy {
                mode: ClipboardDownloadMode::SizeLimit,
                limit_bytes: 100 * MIB,
            }
        );

        let dev_remote = DeviceId::from_ed25519_pub(&[2u8; 32]);
        let dev_local = DeviceId::from_ed25519_pub(&[1u8; 32]);
        let make_rec = |ms: u64, pt: PasteType, bytes: u64| PasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: dev_remote,
            created_hlc: HlcTimestamp::new(ms, 0, dev_remote),
            updated_hlc: HlcTimestamp::new(ms, 0, dev_remote),
            primary_type: pt,
            content_hash: [4; 32],
            representations: vec![PasteRepresentation {
                rep_type: pt,
                mime_type: if pt == PasteType::Image {
                    "image/png".into()
                } else {
                    "text/plain".into()
                },
                inline_data: (!pt.is_media_or_file()).then(|| b"hello linux".to_vec()),
                blob_ref: pt.is_media_or_file().then(|| BlobRef {
                    blob_hash: [4; 32],
                    total_size_bytes: bytes,
                    file_name: Some("doc.pdf".into()),
                    image_width: None,
                    image_height: None,
                    thumbnail_bytes: None,
                    file_manifest: if pt == PasteType::File {
                        vec![FileEntry {
                            relative_path: "doc.pdf".into(),
                            size_bytes: bytes,
                            blake3: [4; 32],
                            is_dir: false,
                            unix_mode: None,
                        }]
                    } else {
                        Vec::new()
                    },
                }),
                size_bytes: bytes,
            }],
            source_app_id: None,
            source_app_name: None,
            is_code_snippet: false,
            code_language: None,
            color_info: None,
            is_pinned: false,
            is_deleted: false,
            tags: Vec::new(),
            ocr_text: None,
            url_title: None,
            total_size_bytes: bytes,
            expires_at_ms: None,
            relay_seen: Vec::new(),
            otp_info: None,
        };

        let text = make_rec(2000, PasteType::Text, 11);
        let file_100m = make_rec(2001, PasteType::File, 100 * MIB);
        let file_over = make_rec(2002, PasteType::File, 100 * MIB + 1);
        let img_small = make_rec(2003, PasteType::Image, 1024);

        assert!(!evaluate_remote_clipboard_policy(off, &text).should_apply());
        assert!(evaluate_remote_clipboard_policy(text_only, &text).should_apply());
        assert!(!evaluate_remote_clipboard_policy(text_only, &img_small).should_apply());
        assert!(!evaluate_remote_clipboard_policy(text_only, &file_100m).should_apply());
        assert!(evaluate_remote_clipboard_policy(linux_default, &file_100m).should_apply());
        assert!(!evaluate_remote_clipboard_policy(linux_default, &file_over).should_apply());

        // Revision guard: unpolled local clipboard change blocks before prepare & before write
        let mut guard = LinuxRemoteRevisionGuard::new();
        let initial_hash = *blake3::hash(b"initial").as_bytes();
        let local_new_hash = *blake3::hash(b"user copied locally").as_bytes();
        let remote_hash = *blake3::hash(b"remote text").as_bytes();

        guard.seed_initial_hash(initial_hash);
        let gen0 = guard
            .can_accept_remote_paste(Some(initial_hash), HlcTimestamp::new(3000, 0, dev_remote))
            .expect("unchanged clipboard accepts remote paste");

        // User copies locally mid-flight (before monitor polled it) -> commit MUST abort!
        assert!(guard
            .can_commit_remote_paste(gen0, Some(local_new_hash), HlcTimestamp::new(3000, 0, dev_remote))
            .is_err());

        // Monitor captures that local copy at HLC 4000 -> older remote HLC 3500 blocked
        guard.note_local_capture(HlcTimestamp::new(4000, 0, dev_local));
        assert!(guard
            .can_accept_remote_paste(Some(local_new_hash), HlcTimestamp::new(3500, 0, dev_remote))
            .is_err());

        // Newer remote HLC 5000 accepted and applied
        let gen1 = guard
            .can_accept_remote_paste(Some(local_new_hash), HlcTimestamp::new(5000, 0, dev_remote))
            .expect("newer remote HLC accepted");
        assert!(guard
            .can_commit_remote_paste(gen1, Some(local_new_hash), HlcTimestamp::new(5000, 0, dev_remote))
            .is_ok());
        guard.note_self_write(vec![remote_hash], Some(HlcTimestamp::new(5000, 0, dev_remote)));

        // Subsequent remote HLC 6000 sees our own self-write hash -> NOT treated as local user edit
        let gen2 = guard
            .can_accept_remote_paste(Some(remote_hash), HlcTimestamp::new(6000, 0, dev_remote))
            .expect("self-written hash allows newer remote paste");
        assert!(guard
            .can_commit_remote_paste(gen2, Some(remote_hash), HlcTimestamp::new(6000, 0, dev_remote))
            .is_ok());
    }

    #[test]
    fn self_write_ring_suppresses_back_to_back_remote_pastes_without_echo() {
        let mut monitor = LinuxMonitorState::new();
        let mut tracker = SelfWriteTracker::new();

        let _g1 = tracker.begin_write("remote-1");
        let _g2 = tracker.begin_write("remote-2");

        // Monitor finishes an in-flight read of remote-1 after remote-2 already began writing:
        // remote-1 is suppressed AND remote-2 stays suppressed on the next poll!
        assert_eq!(
            monitor.on_poll_result(Ok(Some("remote-1".into())), &mut tracker),
            LinuxPollDecision::SuppressedSelfWrite {
                recovered: false,
                next_delay: NORMAL_POLL_INTERVAL,
            }
        );
        assert_eq!(
            monitor.on_poll_result(Ok(Some("remote-2".into())), &mut tracker),
            LinuxPollDecision::SuppressedSelfWrite {
                recovered: false,
                next_delay: NORMAL_POLL_INTERVAL,
            }
        );
        // Subsequent genuine user copy of remote-1 is captured (not permanently suppressed).
        assert_eq!(
            monitor.on_poll_result(Ok(Some("remote-1".into())), &mut tracker),
            LinuxPollDecision::Capture {
                text: "remote-1".into(),
                recovered: false,
                next_delay: NORMAL_POLL_INTERVAL,
            }
        );
    }

    #[test]
    fn xdg_autostart_escaping_and_env_validation_handle_special_chars() {
        assert_eq!(
            escape_xdg_desktop_exec("/usr/bin/unisync-desktop"),
            "/usr/bin/unisync-desktop --minimized"
        );
        assert_eq!(
            escape_xdg_desktop_exec("/opt/My Apps/UniSync 100%/$bin/unisync"),
            "\"/opt/My Apps/UniSync 100%%/\\$bin/unisync\" --minimized"
        );
        assert_eq!(
            escape_xdg_desktop_exec("/usr/bin/unisync --minimized"),
            "/usr/bin/unisync --minimized"
        );
        assert!(resolve_xdg_autostart_dir(None, None).is_err());
        assert!(resolve_xdg_autostart_dir(Some(OsStr::new("")), Some(OsStr::new(""))).is_err());
        assert_eq!(
            resolve_xdg_autostart_dir(None, Some(OsStr::new("/home/alice"))).unwrap(),
            PathBuf::from("/home/alice/.config/autostart")
        );
        assert!(wayland_exclusion_blocks_capture(
            Some(OsStr::new("wayland-0")),
            Some(OsStr::new(":0")),
            &[],
            &["KeePassXC".into()]
        ));
        assert!(!wayland_exclusion_blocks_capture(
            Some(OsStr::new("")),
            Some(OsStr::new(":0")),
            &[],
            &["KeePassXC".into()]
        ));
    }

    #[test]
    fn spilled_large_text_with_blob_ref_applies_under_text_only_and_size_limit() {
        use unisync_protocol::{BlobRef, DeviceId, PasteRepresentation, PasteType};
        use uuid::Uuid;

        let dev = DeviceId::from_ed25519_pub(&[7u8; 32]);
        let hlc = HlcTimestamp::new(1_000, 0, dev);
        let spilled_text = PasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: dev,
            created_hlc: hlc,
            updated_hlc: hlc,
            primary_type: PasteType::Text,
            content_hash: [0x42; 32],
            representations: vec![PasteRepresentation {
                rep_type: PasteType::Text,
                mime_type: "text/plain; charset=utf-8".into(),
                inline_data: Some(b"8 KiB preview...".to_vec()),
                blob_ref: Some(BlobRef {
                    blob_hash: [0x42; 32],
                    total_size_bytes: 96 * 1024,
                    file_name: None,
                    image_width: None,
                    image_height: None,
                    thumbnail_bytes: None,
                    file_manifest: Vec::new(),
                }),
                size_bytes: 96 * 1024,
            }],
            source_app_id: None,
            source_app_name: None,
            is_code_snippet: false,
            code_language: None,
            color_info: None,
            is_pinned: false,
            is_deleted: false,
            tags: Vec::new(),
            ocr_text: None,
            url_title: None,
            total_size_bytes: 96 * 1024,
            expires_at_ms: None,
            relay_seen: Vec::new(),
            otp_info: None,
        };

        assert!(!is_attachment_record(&spilled_text));
        assert_eq!(record_attachment_bytes(&spilled_text), None);
        assert_eq!(
            evaluate_remote_clipboard_policy(
                ClipboardDownloadPolicy {
                    mode: ClipboardDownloadMode::TextOnly,
                    limit_bytes: 0,
                },
                &spilled_text
            ),
            RemotePastePolicyDecision::ApplyToClipboard
        );
        assert_eq!(
            evaluate_remote_clipboard_policy(
                ClipboardDownloadPolicy {
                    mode: ClipboardDownloadMode::SizeLimit,
                    limit_bytes: 10 * 1024,
                },
                &spilled_text
            ),
            RemotePastePolicyDecision::ApplyToClipboard
        );
        assert_eq!(
            evaluate_remote_clipboard_policy(
                ClipboardDownloadPolicy {
                    mode: ClipboardDownloadMode::Off,
                    limit_bytes: 0,
                },
                &spilled_text
            ),
            RemotePastePolicyDecision::HistoryOnly {
                reason: "policy_off"
            }
        );
    }

    #[test]
    fn classifies_upstream_wl_clipboard_unsupported_diagnostics_without_false_positives() {
        let unsupported_cases = [
            "Compositor doesn't support the wlr-data-control protocol",
            "Compositor doesn't support the wlr-data-control protocol\n",
            "Compositor doesn\u{2019}t support the wlr-data-control protocol",
            "Compositor doesn't support the ext-data-control protocol",
            "Compositor doesn't support the data-control protocol",
            "Compositor does not support the data-control protocol",
            "Compositor does not support the wlr-data-control protocol",
            "The Wayland compositor does not support the zwlr_data_control_manager_v1 protocol",
            "Error: zwlr_data_control_manager_v1 is not supported",
            "ext_data_control_manager_v1 unsupported by compositor",
            "ext-data-control protocol not supported",
            "No data control protocol available",
            "Error: no data-control",
            "Missing required protocol: zwlr_data_control_manager_v1",
            "COMPOSITOR DOESN'T SUPPORT THE WLR-DATA-CONTROL PROTOCOL",
        ];
        for stderr in unsupported_cases {
            assert_eq!(
                classify_backend_stderr(stderr),
                BackendFailureKind::CompositorUnsupported,
                "expected CompositorUnsupported for stderr={stderr:?}"
            );
            assert_eq!(
                classify_wayland_watch_stderr(stderr),
                WaylandWatchExitKind::CompositorUnsupported,
                "expected watch CompositorUnsupported for stderr={stderr:?}"
            );
        }

        // Transient exits, broken pipes, compositor restarts, missing display, and protocol
        // runtime errors MUST NOT latch CompositorUnsupported!
        let transient_cases = [
            "",
            "   \n",
            "Broken pipe",
            "wl-paste: write error: Broken pipe",
            "Failed to connect to a Wayland display",
            "The Wayland connection broke. Did the Wayland compositor die?",
            "WAYLAND_DISPLAY is not set",
            "XDG_RUNTIME_DIR is not set",
            "Error: Can't open display: :0",
            "Connection refused",
            "Nothing is copied",
            "No selection",
            "Error: target STRING not available",
            "zwlr_data_control_device_v1: Broken pipe",
            "wlr-data-control: connection reset by peer during compositor restart",
        ];
        for stderr in transient_cases {
            assert_ne!(
                classify_backend_stderr(stderr),
                BackendFailureKind::CompositorUnsupported,
                "must NOT misclassify transient stderr={stderr:?} as CompositorUnsupported"
            );
            assert_eq!(
                classify_wayland_watch_stderr(stderr),
                WaylandWatchExitKind::Transient,
                "expected watch Transient for stderr={stderr:?}"
            );
        }
    }

    #[test]
    fn x11_owner_generation_fence_cancels_timed_out_owner_without_disturbing_replacement() {
        let fence = X11OwnerGenerationFence::new();
        assert_eq!(fence.current_generation(), 0);
        assert!(!fence.is_current(0));

        // 1. Initial owner starts active and can execute non-cancelled commands.
        let owner1 = fence.issue();
        let cmd1_cancelled = Arc::new(AtomicBool::new(false));
        assert_eq!(owner1.generation(), 1);
        assert!(owner1.can_claim_selection());
        assert!(owner1.can_execute_write(&cmd1_cancelled));

        // 2. Ownership acquisition times out (3s): mark command cancelled and cancel owner1
        //    BEFORE dropping cached handle. Both command and owner are fenced immediately,
        //    even before any replacement owner starts.
        cmd1_cancelled.store(true, Ordering::Release);
        owner1.cancel();
        assert!(owner1.is_cancelled());
        assert!(!owner1.can_claim_selection());
        assert!(!owner1.can_execute_write(&cmd1_cancelled));
        assert!(!fence.is_current(owner1.generation()));

        // 3. Replacement owner starts on a strictly higher generation.
        let owner2 = fence.issue();
        let cmd2_cancelled = Arc::new(AtomicBool::new(false));
        assert!(owner2.generation() > owner1.generation());
        assert!(owner2.can_claim_selection());
        assert!(owner2.can_execute_write(&cmd2_cancelled));

        // 4. Delayed old owner1 waking late (and even calling cancel() idempotently during
        //    cleanup) CANNOT claim selection and CANNOT invalidate owner2!
        assert!(!owner1.can_claim_selection());
        owner1.cancel();
        assert!(owner2.can_claim_selection());
        assert!(owner2.can_execute_write(&cmd2_cancelled));

        // 5. Direct supersession (e.g. DISPLAY switch) fences owner2 via generation even
        //    before owner2.cancel() runs.
        let owner3 = fence.issue();
        assert!(owner3.generation() > owner2.generation());
        assert!(!owner2.can_claim_selection());
        assert!(owner3.can_claim_selection());
        owner2.cancel();
        assert!(owner3.can_claim_selection());
    }

    #[test]
    fn evaluate_remote_clipboard_policy_always_skips_replicated_otp_records() {
        use unisync_protocol::{
            DeviceId, OtpChannel, OtpInfo, PasteRepresentation, PasteType, PlatformKind,
        };
        use uuid::Uuid;

        let dev = DeviceId::from_ed25519_pub(&[9u8; 32]);
        let hlc = HlcTimestamp::new(10_000, 0, dev);
        let base_record = PasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: dev,
            created_hlc: hlc,
            updated_hlc: hlc,
            primary_type: PasteType::Text,
            content_hash: [0x11; 32],
            representations: vec![PasteRepresentation {
                rep_type: PasteType::Text,
                mime_type: "text/plain; charset=utf-8".into(),
                inline_data: Some(b"482910".to_vec()),
                blob_ref: None,
                size_bytes: 6,
            }],
            source_app_id: None,
            source_app_name: None,
            is_code_snippet: false,
            code_language: None,
            color_info: None,
            is_pinned: false,
            is_deleted: false,
            tags: Vec::new(),
            ocr_text: None,
            url_title: None,
            total_size_bytes: 6,
            expires_at_ms: Some(10_000 + 180_000),
            relay_seen: Vec::new(),
            otp_info: None,
        };

        let mut otp_record = base_record.clone();
        otp_record.otp_info = Some(OtpInfo {
            code: "482910".into(),
            normalized_code: "482910".into(),
            service_name: Some("GitHub".into()),
            domain_hint: Some("github.com".into()),
            channel: OtpChannel::Notification,
            sender_label: Some("GitHub".into()),
            confidence: 95,
            consumed_at_ms: None,
        });

        let policies = [
            ClipboardDownloadPolicy {
                mode: ClipboardDownloadMode::Off,
                limit_bytes: 0,
            },
            ClipboardDownloadPolicy {
                mode: ClipboardDownloadMode::TextOnly,
                limit_bytes: 0,
            },
            ClipboardDownloadPolicy::for_platform(PlatformKind::Linux),
        ];

        for policy in policies {
            let decision = evaluate_remote_clipboard_policy(policy, &otp_record);
            assert_eq!(
                decision,
                RemotePastePolicyDecision::HistoryOnly {
                    reason: "otp_managed_by_desktop_worker"
                },
                "replicated OTP must NEVER be auto-applied by generic RemotePaste under {policy:?}"
            );
            assert!(!decision.should_apply());
        }

        // Ordinary non-OTP text still applies normally under TextOnly and SizeLimit.
        assert_eq!(
            evaluate_remote_clipboard_policy(
                ClipboardDownloadPolicy {
                    mode: ClipboardDownloadMode::TextOnly,
                    limit_bytes: 0,
                },
                &base_record
            ),
            RemotePastePolicyDecision::ApplyToClipboard
        );
        assert_eq!(
            evaluate_remote_clipboard_policy(
                ClipboardDownloadPolicy::for_platform(PlatformKind::Linux),
                &base_record
            ),
            RemotePastePolicyDecision::ApplyToClipboard
        );
    }

    #[test]
    fn x11_command_queue_timeout_cancellation_never_deadlocks_while_worker_is_blocked() {
        use std::sync::mpsc;

        struct TestCmd {
            id: u32,
            cancelled: Arc<AtomicBool>,
            ack: mpsc::Sender<Result<(), &'static str>>,
        }

        let fence = X11OwnerGenerationFence::new();
        let token = fence.issue();
        let queue = Arc::new(X11CommandQueue::<TestCmd>::new(token));

        let (entered_io_tx, entered_io_rx) = mpsc::channel::<u32>();
        let (release_io_tx, release_io_rx) = mpsc::channel::<()>();

        let worker_queue = Arc::clone(&queue);
        let worker = std::thread::spawn(move || {
            let mut claimed_ids = Vec::new();
            while let Some(cmd) = worker_queue.pop_next() {
                if !worker_queue.token().can_execute_write(&cmd.cancelled) {
                    let _ = cmd.ack.send(Err("cancelled_before_io"));
                    break;
                }
                // Simulate blocking X11 I/O (e.g. wedged `obtain_server_timestamp` /
                // `get_selection_owner`). Because `pop_next` dropped the queue MutexGuard
                // BEFORE returning, timeout cancellation MUST NOT deadlock here!
                let _ = entered_io_tx.send(cmd.id);
                let _ = release_io_rx.recv();

                if !worker_queue.token().can_execute_write(&cmd.cancelled) {
                    let _ = cmd.ack.send(Err("cancelled_after_io"));
                    break;
                }
                claimed_ids.push(cmd.id);
                let _ = cmd.ack.send(Ok(()));
            }
            claimed_ids
        });

        // Enqueue cmd #1 (will block in simulated X11 I/O) and cmd #2 (queued behind #1).
        let (ack1_tx, ack1_rx) = mpsc::channel();
        let cmd1_cancelled = Arc::new(AtomicBool::new(false));
        assert!(queue.enqueue_or_cancel(
            TestCmd {
                id: 1,
                cancelled: Arc::clone(&cmd1_cancelled),
                ack: ack1_tx,
            },
            |_| panic!("active queue must accept cmd #1"),
        ));

        // Wait until worker is actively blocked INSIDE simulated X11 I/O.
        assert_eq!(
            entered_io_rx
                .recv_timeout(Duration::from_secs(2))
                .expect("worker must enter simulated blocking X11 I/O"),
            1
        );

        let (ack2_tx, ack2_rx) = mpsc::channel();
        let cmd2_cancelled = Arc::new(AtomicBool::new(false));
        assert!(queue.enqueue_or_cancel(
            TestCmd {
                id: 2,
                cancelled: Arc::clone(&cmd2_cancelled),
                ack: ack2_tx,
            },
            |_| panic!("active queue must accept cmd #2 while worker is in I/O"),
        ));

        // Timeout waiting on cmd #1 -> cancel while worker is STILL blocked in X11 I/O!
        let start = Instant::now();
        assert!(ack1_rx.recv_timeout(Duration::from_millis(40)).is_err());
        cmd1_cancelled.store(true, Ordering::Release);
        let drained = queue.cancel_and_drain();
        for cmd in drained {
            cmd.cancelled.store(true, Ordering::Release);
            let _ = cmd.ack.send(Err("cancelled_by_timeout"));
        }
        let cancel_elapsed = start.elapsed();

        assert!(
            cancel_elapsed < Duration::from_millis(500),
            "timeout cancellation must return promptly without deadlocking on stalled worker (took {cancel_elapsed:?})"
        );
        assert!(queue.is_cancelled());
        assert!(!queue.token().can_claim_selection());
        assert!(cmd2_cancelled.load(Ordering::Acquire));
        assert_eq!(
            ack2_rx.recv_timeout(Duration::from_millis(100)),
            Ok(Err("cancelled_by_timeout"))
        );

        // Subsequent enqueues into the cancelled queue must fail immediately without blocking.
        let (ack3_tx, _ack3_rx) = mpsc::channel();
        let mut rejected_id = None;
        assert!(!queue.enqueue_or_cancel(
            TestCmd {
                id: 3,
                cancelled: Arc::new(AtomicBool::new(false)),
                ack: ack3_tx,
            },
            |cmd| rejected_id = Some(cmd.id),
        ));
        assert_eq!(rejected_id, Some(3));

        // Unblock worker and verify it exits cleanly without claiming ownership.
        let _ = release_io_tx.send(());
        let claimed = worker.join().expect("worker must exit cleanly");
        assert!(
            claimed.is_empty(),
            "stalled worker must NOT claim selection after timeout cancellation"
        );
    }

    #[test]
    fn x11_wake_mailbox_never_blocks_caller_on_unwritable_wake_socket_or_stalled_owner() {
        use std::sync::mpsc;

        let wake = Arc::new(X11WakeMailbox::new());
        let (entered_blocked_flush_tx, entered_blocked_flush_rx) = mpsc::channel();
        let (release_flush_tx, release_flush_rx) = mpsc::channel::<()>();

        let wake_worker = Arc::clone(&wake);
        let worker = std::thread::spawn(move || {
            let mut seen = Vec::new();
            loop {
                match wake_worker.wait_next() {
                    X11WakeKind::Write => {
                        seen.push(X11WakeKind::Write);
                        // Simulate a backpressured / unwritable X11 wake socket stalling flush().
                        let _ = entered_blocked_flush_tx.send(());
                        let _ = release_flush_rx.recv();
                    }
                    X11WakeKind::Cancel => {
                        seen.push(X11WakeKind::Cancel);
                        break;
                    }
                }
            }
            seen
        });

        // First wake enters simulated blocked flush().
        assert!(wake.signal_write());
        entered_blocked_flush_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("wake worker must enter simulated blocking flush");

        // Second dispatch wake AND timeout cancellation MUST both return promptly even while
        // the wake socket flush is completely wedged!
        let start = Instant::now();
        assert!(wake.signal_write());
        wake.signal_cancel();
        assert!(!wake.signal_write());
        let elapsed = start.elapsed();
        assert!(
            elapsed < Duration::from_millis(250),
            "wake signaling and cancellation must never block on wedged X11 wake I/O (took {elapsed:?})"
        );

        let _ = release_flush_tx.send(());
        let seen = worker.join().expect("wake worker must exit cleanly");
        assert_eq!(seen, vec![X11WakeKind::Write, X11WakeKind::Cancel]);
    }

    #[test]
    fn classifies_wl_clipboard_2_2_1_and_2_3_0_verbatim_diagnostics() {
        // 1. Verbatim upstream wl-clipboard 2.2.1 & 2.3.0 unsupported data-control diagnostics
        //    including all four watch-mode / build-time messages from src/util/misc.c.
        let unsupported = [
            "The compositor does not seem to support the data-control protocol",
            "The compositor does not seem to support the data-control protocol\n",
            "The compositor does not seem to support the wlr-data-control protocol",
            "The compositor does not seem to support the ext-data-control protocol",
            "Compositor doesn't support the wlr-data-control protocol",
            "Compositor doesn't support the ext-data-control protocol",
            "Watch mode requires a compositor that supports the wlr-data-control protocol",
            "Watch mode requires a compositor that supports the data-control protocol",
            "Watch mode requires a compositor that supports the wlr-data-control or ext-data-control protocol",
            "wl-clipboard was built without support for the wlr-data-control protocol",
            "wl-clipboard was built without support for the data-control protocol",
            "wl-clipboard was built without support for the wlr-data-control or ext-data-control protocol",
        ];
        for stderr in unsupported {
            assert_eq!(
                classify_backend_stderr(stderr),
                BackendFailureKind::CompositorUnsupported,
                "expected CompositorUnsupported for {stderr:?}"
            );
            assert_eq!(
                classify_wayland_watch_stderr(stderr),
                WaylandWatchExitKind::CompositorUnsupported,
                "expected watch CompositorUnsupported for {stderr:?}"
            );
        }

        // 2. Verbatim upstream wl-clipboard 2.2.1 & 2.3.0 connection/display failures
        //    (must classify as DisplayOrBackendUnavailable, and watch-mode Transient so retry runs).
        let unavailable = [
            "Failed to connect to a Wayland server: No such file or directory",
            "Failed to connect to a Wayland server: Permission denied\n",
            "Failed to connect to a Wayland server: No such file or directory\nNote: WAYLAND_DISPLAY is unset (falling back to wayland-0)\n",
            "Wayland display connection lost",
            "The Wayland connection broke. Did the Wayland compositor die?",
            "Broken pipe",
            "wl-paste: write error: Broken pipe",
            "Connection reset by peer",
        ];
        for stderr in unavailable {
            assert_eq!(
                classify_backend_stderr(stderr),
                BackendFailureKind::DisplayOrBackendUnavailable,
                "expected DisplayOrBackendUnavailable for {stderr:?}"
            );
            assert_eq!(
                classify_wayland_watch_stderr(stderr),
                WaylandWatchExitKind::Transient,
                "expected watch Transient for {stderr:?}"
            );
        }

        // 3. Verbatim empty-selection / missing-type diagnostics (normal non-error empty state).
        let empty = [
            "Nothing is copied",
            "Nothing is copied\n",
            "No selection",
            "No suitable type of content copied",
            "",
        ];
        for stderr in empty {
            assert_eq!(
                classify_backend_stderr(stderr),
                BackendFailureKind::EmptyOrUnsupportedType,
                "expected EmptyOrUnsupportedType for {stderr:?}"
            );
            assert_eq!(
                classify_wayland_watch_stderr(stderr),
                WaylandWatchExitKind::Transient,
                "expected watch Transient for {stderr:?}"
            );
        }
    }

    #[test]
    fn clear_clipboard_if_matches_handles_wayland_x11_fallback_and_edge_cases() {
        #[derive(Default)]
        struct MockClearBackend {
            backend: Option<DisplayBackend>,
            x11_fallback: bool,
            wayland_text: Option<Result<Option<String>, LinuxPlatformError>>,
            wayland_clear_err: Option<LinuxPlatformError>,
            x11_text: Option<Result<Option<String>, LinuxPlatformError>>,
            wayland_clear_calls: Vec<(String, Vec<String>)>,
            x11_clear_calls: usize,
            marked_wayland_unsupported: bool,
            wayland_read_calls: usize,
            x11_read_calls: usize,
        }

        impl LinuxClipboardClearBackend for MockClearBackend {
            fn active_backend(&self) -> DisplayBackend {
                self.backend.unwrap_or(DisplayBackend::Wayland)
            }

            fn has_x11_fallback(&self) -> bool {
                self.x11_fallback
            }

            fn read_wayland_text(&mut self) -> Result<Option<String>, LinuxPlatformError> {
                self.wayland_read_calls += 1;
                self.wayland_text.take().unwrap_or(Ok(None))
            }

            fn clear_wayland_clipboard(
                &mut self,
                program: &str,
                args: &[&str],
            ) -> Result<(), LinuxPlatformError> {
                self.wayland_clear_calls.push((
                    program.to_string(),
                    args.iter().map(|s| (*s).to_string()).collect(),
                ));
                if let Some(err) = self.wayland_clear_err.take() {
                    return Err(err);
                }
                Ok(())
            }

            fn mark_wayland_unsupported(&mut self) {
                self.marked_wayland_unsupported = true;
            }

            fn read_x11_text(&mut self) -> Result<Option<String>, LinuxPlatformError> {
                self.x11_read_calls += 1;
                self.x11_text.take().unwrap_or(Ok(None))
            }

            fn clear_x11_clipboard(&mut self) -> Result<(), LinuxPlatformError> {
                self.x11_clear_calls += 1;
                Ok(())
            }
        }

        // 1. Wayland matching (including surrounding whitespace) -> invokes `wl-copy --clear` and returns Ok(true).
        let mut wl_match = MockClearBackend {
            backend: Some(DisplayBackend::Wayland),
            wayland_text: Some(Ok(Some(" 482910\n".into()))),
            ..Default::default()
        };
        assert!(clear_clipboard_if_matches_with("482910", &mut wl_match).unwrap());
        assert_eq!(
            wl_match.wayland_clear_calls,
            vec![("wl-copy".to_string(), vec!["--clear".to_string()])]
        );
        assert_eq!(wl_match.x11_clear_calls, 0);

        // 2. Wayland non-matching -> does NOT clear, returns Ok(false).
        let mut wl_mismatch = MockClearBackend {
            backend: Some(DisplayBackend::Wayland),
            wayland_text: Some(Ok(Some("user copied something else".into()))),
            ..Default::default()
        };
        assert!(!clear_clipboard_if_matches_with("482910", &mut wl_mismatch).unwrap());
        assert!(wl_mismatch.wayland_clear_calls.is_empty());

        // 3. Wayland empty clipboard -> does NOT clear, returns Ok(false).
        let mut wl_empty = MockClearBackend {
            backend: Some(DisplayBackend::Wayland),
            wayland_text: Some(Ok(None)),
            ..Default::default()
        };
        assert!(!clear_clipboard_if_matches_with("482910", &mut wl_empty).unwrap());
        assert!(wl_empty.wayland_clear_calls.is_empty());

        // 4. Empty / whitespace expected -> short-circuits WITHOUT reading or clearing!
        let mut empty_expected = MockClearBackend {
            backend: Some(DisplayBackend::Wayland),
            wayland_text: Some(Ok(Some("   ".into()))),
            ..Default::default()
        };
        assert!(!clear_clipboard_if_matches_with("", &mut empty_expected).unwrap());
        assert!(!clear_clipboard_if_matches_with("   \t\n", &mut empty_expected).unwrap());
        assert_eq!(empty_expected.wayland_read_calls, 0);
        assert!(empty_expected.wayland_clear_calls.is_empty());

        // 5. X11 matching -> clears X11 clipboard and returns Ok(true).
        let mut x11_match = MockClearBackend {
            backend: Some(DisplayBackend::X11),
            x11_text: Some(Ok(Some("991204".into()))),
            ..Default::default()
        };
        assert!(clear_clipboard_if_matches_with(" 991204 ", &mut x11_match).unwrap());
        assert_eq!(x11_match.x11_clear_calls, 1);
        assert!(x11_match.wayland_clear_calls.is_empty());

        // 6. X11 non-matching and empty clipboard -> does NOT clear, returns Ok(false).
        let mut x11_mismatch = MockClearBackend {
            backend: Some(DisplayBackend::X11),
            x11_text: Some(Ok(Some("different".into()))),
            ..Default::default()
        };
        assert!(!clear_clipboard_if_matches_with("991204", &mut x11_mismatch).unwrap());
        assert_eq!(x11_mismatch.x11_clear_calls, 0);

        let mut x11_empty = MockClearBackend {
            backend: Some(DisplayBackend::X11),
            x11_text: Some(Ok(None)),
            ..Default::default()
        };
        assert!(!clear_clipboard_if_matches_with("991204", &mut x11_empty).unwrap());
        assert_eq!(x11_empty.x11_clear_calls, 0);

        // 7. Wayland compositor lacking data-control with XWayland DISPLAY -> marks unsupported
        //    and falls back to X11 read + clear cleanly!
        let mut wl_fallback = MockClearBackend {
            backend: Some(DisplayBackend::Wayland),
            x11_fallback: true,
            wayland_text: Some(Err(LinuxPlatformError::CompositorUnsupported(
                "The compositor does not seem to support the data-control protocol".into(),
            ))),
            x11_text: Some(Ok(Some("731842".into()))),
            ..Default::default()
        };
        assert!(clear_clipboard_if_matches_with("731842", &mut wl_fallback).unwrap());
        assert!(wl_fallback.marked_wayland_unsupported);
        assert_eq!(wl_fallback.x11_read_calls, 1);
        assert_eq!(wl_fallback.x11_clear_calls, 1);
    }
}
