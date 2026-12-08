//! Pure-Rust Linux clipboard self-write echo suppression, display detection,
//! and availability recovery state machine.
//!
//! Compiled across all platforms so feedback-loop, multi-type self-write suppression,
//! and recovery regressions run in unit tests without requiring X11/Wayland utilities.

use crate::DisplayBackend;
use std::ffi::OsStr;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

pub const NORMAL_POLL_INTERVAL: Duration = Duration::from_millis(250);
pub const MIN_RECOVERY_BACKOFF: Duration = Duration::from_millis(500);
pub const MAX_RECOVERY_BACKOFF: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq)]
struct SelfWriteEntry {
    hashes: Vec<[u8; 32]>,
    generation: u64,
}

/// Tracks UniSync's own outbound Linux clipboard writes (text, rich text, images, files) so
/// the polling monitor suppresses immediate self-echoes without permanently ignoring future
/// manual copies of the same payload.
#[derive(Debug, Default)]
pub struct SelfWriteTracker {
    active: Option<SelfWriteEntry>,
    next_generation: u64,
}

impl SelfWriteTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers an outbound self-write for plain text BEFORE invoking the OS clipboard.
    pub fn begin_write(&mut self, text: &str) -> u64 {
        let hash = *blake3::hash(text.as_bytes()).as_bytes();
        self.begin_write_hashes(vec![hash])
    }

    /// Registers one or more equivalent payload fingerprints for an outbound self-write
    /// (e.g. primary image hash + transcoded PNG hash, or rich-text hash + plain fallback hash).
    pub fn begin_write_hashes(&mut self, hashes: Vec<[u8; 32]>) -> u64 {
        self.next_generation = self.next_generation.wrapping_add(1);
        let generation = self.next_generation;
        self.active = Some(SelfWriteEntry { hashes, generation });
        generation
    }

    /// Reverts a registered self-write if the clipboard utility failed, unless a newer write
    /// already superseded it.
    pub fn abort_write(&mut self, generation: u64) {
        if self.active.as_ref().is_some_and(|e| e.generation == generation) {
            self.active = None;
        }
    }

    /// Clears the active self-write entry if it matches `hash`.
    pub fn clear_if_matches(&mut self, hash: &[u8; 32]) {
        if self.active.as_ref().is_some_and(|e| e.hashes.contains(hash)) {
            self.active = None;
        }
    }

    /// Checks whether `observed_hash` matches an active self-write.
    ///
    /// - If it matches, consumes (clears) the active entry and returns `true` (suppress echo).
    /// - If it differs, clears the stale entry (the user overwrote the clipboard) and returns `false`.
    pub fn consume_or_clear_on_observed(&mut self, observed_hash: &[u8; 32]) -> bool {
        match &self.active {
            Some(entry) if entry.hashes.contains(observed_hash) => {
                self.active = None;
                true
            }
            Some(_) => {
                self.active = None;
                false
            }
            None => false,
        }
    }
}

static GLOBAL_SELF_WRITE: OnceLock<Mutex<SelfWriteTracker>> = OnceLock::new();

pub fn global_self_write_tracker() -> &'static Mutex<SelfWriteTracker> {
    GLOBAL_SELF_WRITE.get_or_init(|| Mutex::new(SelfWriteTracker::new()))
}

pub fn begin_global_self_write(text: &str) -> u64 {
    global_self_write_tracker()
        .lock()
        .expect("linux self-write tracker lock")
        .begin_write(text)
}

pub fn begin_global_self_write_hashes(hashes: Vec<[u8; 32]>) -> u64 {
    global_self_write_tracker()
        .lock()
        .expect("linux self-write tracker lock")
        .begin_write_hashes(hashes)
}

pub fn abort_global_self_write(generation: u64) {
    global_self_write_tracker()
        .lock()
        .expect("linux self-write tracker lock")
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

/// Classifies non-zero stderr output from `wl-paste` / `xclip` / `xsel` into either
/// an empty/non-matching clipboard or a display-server / backend unavailability error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendFailureKind {
    EmptyOrUnsupportedType,
    CompositorUnsupported,
    DisplayOrBackendUnavailable,
}

pub fn classify_backend_stderr(stderr: &str) -> BackendFailureKind {
    let lower = stderr.to_ascii_lowercase();
    if lower.contains("compositor does not support") {
        BackendFailureKind::CompositorUnsupported
    } else if lower.contains("can't open display")
        || lower.contains("cannot open display")
        || lower.contains("failed to connect to a wayland display")
        || lower.contains("wayland_display")
        || lower.contains("xdg_runtime_dir")
        || lower.contains("no protocol specified")
        || lower.contains("authorization required")
        || lower.contains("unable to connect")
        || lower.contains("connection refused")
    {
        BackendFailureKind::DisplayOrBackendUnavailable
    } else {
        BackendFailureKind::EmptyOrUnsupportedType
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
}
