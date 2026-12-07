//! Deterministic Windows clipboard same-revision retry tracker for transient contention.
//!
//! Ensures that when `OpenClipboard` or delayed format rendering fails transiently for a given
//! Win32 clipboard sequence number, UniSync does NOT prematurely advance its committed sequence
//! watermark and instead retries the SAME revision with bounded exponential backoff unless a
//! newer clipboard sequence supersedes it.

use std::time::Duration;

pub const DEFAULT_INITIAL_COALESCE: Duration = Duration::from_millis(60);
pub const DEFAULT_MAX_SAME_REV_RETRIES: u32 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttemptOutcome {
    /// Snapshot was captured or definitively ignored (self-origin / privacy policy / no capturable formats).
    Completed,
    /// Transient contention (e.g. `OpenClipboard` busy or advertised delayed format transiently empty).
    TransientContention,
    /// Clipboard sequence moved while coalescing or mid-read (torn read).
    Superseded { observed_seq: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NextRetryStep {
    /// No further work for this worker.
    Done,
    /// Retry the exact same revision after `delay`.
    RetrySameRevision {
        seq: u32,
        next_attempt: u32,
        delay: Duration,
    },
    /// Follow the newly observed sequence number (e.g. after a torn read).
    FollowRevision { seq: u32, delay: Duration },
    /// Exhausted bounded retry budget for this revision; `in_flight` is cleared without
    /// permanently suppressing future notifications if the OS signals again.
    Exhausted,
}

/// Pure-Rust state machine tracking committed vs in-flight Windows clipboard revisions.
#[derive(Debug, Clone)]
pub struct WindowsRevisionTracker {
    committed_seq: Option<u32>,
    in_flight_seq: Option<u32>,
    max_retries: u32,
}

impl WindowsRevisionTracker {
    pub fn new(initial_seq: u32, max_retries: u32) -> Self {
        Self {
            committed_seq: Some(initial_seq),
            in_flight_seq: None,
            max_retries,
        }
    }

    pub fn committed_seq(&self) -> Option<u32> {
        self.committed_seq
    }

    pub fn in_flight_seq(&self) -> Option<u32> {
        self.in_flight_seq
    }

    /// Records the sequence number produced by UniSync's own clipboard write so the monitor
    /// never recaptures it.
    pub fn mark_self_write(&mut self, seq: u32) {
        self.committed_seq = Some(seq);
        if self.in_flight_seq == Some(seq) {
            self.in_flight_seq = None;
        }
    }

    /// Called when `WM_CLIPBOARDUPDATE` arrives for `seq`.
    /// Returns `true` iff a capture/retry task should be launched for `seq`.
    pub fn begin_update(&mut self, seq: u32) -> bool {
        if self.committed_seq == Some(seq) || self.in_flight_seq == Some(seq) {
            return false;
        }
        self.in_flight_seq = Some(seq);
        true
    }

    /// Called after each capture attempt for `(seq, attempt)` (0-indexed).
    pub fn finish_attempt(
        &mut self,
        seq: u32,
        attempt: u32,
        outcome: AttemptOutcome,
    ) -> NextRetryStep {
        match outcome {
            AttemptOutcome::Completed => {
                self.committed_seq = Some(seq);
                if self.in_flight_seq == Some(seq) {
                    self.in_flight_seq = None;
                }
                NextRetryStep::Done
            }
            AttemptOutcome::TransientContention => {
                if self.committed_seq == Some(seq) || self.in_flight_seq != Some(seq) {
                    return NextRetryStep::Done;
                }
                if attempt < self.max_retries {
                    let next_attempt = attempt + 1;
                    NextRetryStep::RetrySameRevision {
                        seq,
                        next_attempt,
                        delay: backoff_delay(next_attempt),
                    }
                } else {
                    self.in_flight_seq = None;
                    NextRetryStep::Exhausted
                }
            }
            AttemptOutcome::Superseded { observed_seq } => {
                if self.in_flight_seq == Some(seq) {
                    self.in_flight_seq = None;
                }
                if observed_seq != seq
                    && self.committed_seq != Some(observed_seq)
                    && self.in_flight_seq != Some(observed_seq)
                {
                    self.in_flight_seq = Some(observed_seq);
                    NextRetryStep::FollowRevision {
                        seq: observed_seq,
                        delay: DEFAULT_INITIAL_COALESCE,
                    }
                } else {
                    NextRetryStep::Done
                }
            }
        }
    }
}

/// Bounded exponential backoff for same-revision contention retries:
/// attempt 1 -> 80ms, 2 -> 160ms, 3 -> 320ms, 4 -> 640ms, 5+ -> 1000ms.
pub fn backoff_delay(next_attempt: u32) -> Duration {
    let shift = next_attempt.saturating_sub(1).min(4);
    let ms = (80u64 << shift).min(1000);
    Duration::from_millis(ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_same_revision_on_transient_contention_until_success() {
        let mut tracker = WindowsRevisionTracker::new(10, 3);
        assert!(!tracker.begin_update(10));

        assert!(tracker.begin_update(11));
        // Duplicate notification while rev 11 is in-flight is coalesced
        assert!(!tracker.begin_update(11));

        // Attempt 0 hits transient contention -> must retry SAME rev 11 and NOT commit 11
        let step1 = tracker.finish_attempt(11, 0, AttemptOutcome::TransientContention);
        assert_eq!(
            step1,
            NextRetryStep::RetrySameRevision {
                seq: 11,
                next_attempt: 1,
                delay: Duration::from_millis(80),
            }
        );
        assert_eq!(tracker.committed_seq(), Some(10));
        assert_eq!(tracker.in_flight_seq(), Some(11));

        // Attempt 1 hits transient contention again -> retry with 160ms backoff
        let step2 = tracker.finish_attempt(11, 1, AttemptOutcome::TransientContention);
        assert_eq!(
            step2,
            NextRetryStep::RetrySameRevision {
                seq: 11,
                next_attempt: 2,
                delay: Duration::from_millis(160),
            }
        );

        // Attempt 2 succeeds -> rev 11 committed, subsequent rev 11 updates skipped
        assert_eq!(
            tracker.finish_attempt(11, 2, AttemptOutcome::Completed),
            NextRetryStep::Done
        );
        assert_eq!(tracker.committed_seq(), Some(11));
        assert_eq!(tracker.in_flight_seq(), None);
        assert!(!tracker.begin_update(11));
    }

    #[test]
    fn newer_revision_supersedes_retrying_revision_cleanly() {
        let mut tracker = WindowsRevisionTracker::new(1, 3);
        assert!(tracker.begin_update(2));
        // Rev 3 arrives while rev 2 is retrying
        assert!(tracker.begin_update(3));
        // Stale rev 2 finishes with contention -> ignored because rev 3 is now in-flight
        assert_eq!(
            tracker.finish_attempt(2, 0, AttemptOutcome::TransientContention),
            NextRetryStep::Done
        );
        assert_eq!(tracker.in_flight_seq(), Some(3));
        // Rev 3 completes
        assert_eq!(
            tracker.finish_attempt(3, 0, AttemptOutcome::Completed),
            NextRetryStep::Done
        );
        assert_eq!(tracker.committed_seq(), Some(3));
    }

    #[test]
    fn torn_read_follows_observed_revision_and_exhaustion_does_not_permanently_commit() {
        let mut tracker = WindowsRevisionTracker::new(5, 2);
        assert!(tracker.begin_update(6));
        assert_eq!(
            tracker.finish_attempt(6, 0, AttemptOutcome::Superseded { observed_seq: 7 }),
            NextRetryStep::FollowRevision {
                seq: 7,
                delay: DEFAULT_INITIAL_COALESCE,
            }
        );
        assert_eq!(tracker.in_flight_seq(), Some(7));

        // Exhaust retries on rev 7
        assert!(matches!(
            tracker.finish_attempt(7, 0, AttemptOutcome::TransientContention),
            NextRetryStep::RetrySameRevision { seq: 7, next_attempt: 1, .. }
        ));
        assert!(matches!(
            tracker.finish_attempt(7, 1, AttemptOutcome::TransientContention),
            NextRetryStep::RetrySameRevision { seq: 7, next_attempt: 2, .. }
        ));
        assert_eq!(
            tracker.finish_attempt(7, 2, AttemptOutcome::TransientContention),
            NextRetryStep::Exhausted
        );
        assert_eq!(tracker.committed_seq(), Some(5));
        assert_eq!(tracker.in_flight_seq(), None);
        // If OS later sends another update for rev 7 after app unlocks, we can retry it
        assert!(tracker.begin_update(7));
    }

    #[test]
    fn self_write_suppresses_recapture_for_written_sequence() {
        let mut tracker = WindowsRevisionTracker::new(20, 3);
        tracker.mark_self_write(21);
        assert_eq!(tracker.committed_seq(), Some(21));
        assert!(!tracker.begin_update(21));
        assert!(tracker.begin_update(22));
    }
}
