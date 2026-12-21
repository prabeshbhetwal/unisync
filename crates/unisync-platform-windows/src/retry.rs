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
    exhausted_seq: Option<u32>,
    last_self_write_seq: Option<u32>,
    in_flight_seq: Option<u32>,
    pending_seq: Option<u32>,
    max_retries: u32,
}

impl WindowsRevisionTracker {
    pub fn new(initial_seq: u32, max_retries: u32) -> Self {
        Self {
            committed_seq: Some(initial_seq),
            exhausted_seq: None,
            last_self_write_seq: None,
            in_flight_seq: None,
            pending_seq: None,
            max_retries,
        }
    }

    pub fn committed_seq(&self) -> Option<u32> {
        self.committed_seq
    }

    pub fn exhausted_seq(&self) -> Option<u32> {
        self.exhausted_seq
    }

    /// Returns the most recently settled (either committed or retry-exhausted) sequence number
    /// so passive remote paste guards do not wedge permanently after contention exhaustion.
    pub fn settled_seq(&self) -> Option<u32> {
        self.exhausted_seq.or(self.committed_seq)
    }

    pub fn is_settled(&self, seq: u32) -> bool {
        self.committed_seq == Some(seq) || self.exhausted_seq == Some(seq)
    }

    pub fn last_self_write_seq(&self) -> Option<u32> {
        self.last_self_write_seq
    }

    pub fn in_flight_seq(&self) -> Option<u32> {
        self.in_flight_seq
    }

    pub fn pending_seq(&self) -> Option<u32> {
        self.pending_seq
    }

    pub fn has_pending_or_in_flight(&self) -> bool {
        self.pending_seq.is_some() || self.in_flight_seq.is_some()
    }

    /// Returns true if `seq` has already been committed or is currently being processed.
    pub fn is_handled_or_in_flight(&self, seq: u32) -> bool {
        self.committed_seq == Some(seq) || self.in_flight_seq == Some(seq)
    }

    /// Records the sequence number produced by UniSync's own clipboard write so the monitor
    /// never recaptures it.
    pub fn mark_self_write(&mut self, seq: u32) {
        self.committed_seq = Some(seq);
        self.exhausted_seq = None;
        self.last_self_write_seq = Some(seq);
        if self.in_flight_seq == Some(seq) {
            self.in_flight_seq = None;
        }
        if self.pending_seq == Some(seq) {
            self.pending_seq = None;
        }
    }

    /// Records a newly observed `WM_CLIPBOARDUPDATE` sequence number for a single serialized
    /// worker without spawning parallel capture tasks. Returns `true` iff the worker should wake.
    pub fn queue_update(&mut self, seq: u32) -> bool {
        if self.committed_seq == Some(seq)
            || self.in_flight_seq == Some(seq)
            || self.pending_seq == Some(seq)
        {
            return false;
        }
        self.pending_seq = Some(seq);
        true
    }

    /// Claims the latest queued sequence number for the serialized capture worker.
    pub fn take_pending(&mut self) -> Option<u32> {
        let seq = self.pending_seq.take()?;
        if self.committed_seq == Some(seq) {
            return None;
        }
        self.in_flight_seq = Some(seq);
        Some(seq)
    }

    /// Marks a capture completed at `final_seq` (which may differ from `expected_seq` if
    /// delayed OLE rendering incremented the sequence number while we held the clipboard open
    /// under the same owner).
    pub fn complete_revision(&mut self, expected_seq: u32, final_seq: u32) {
        self.committed_seq = Some(final_seq);
        self.exhausted_seq = None;
        if self.last_self_write_seq != Some(final_seq) {
            self.last_self_write_seq = None;
        }
        if self.in_flight_seq == Some(expected_seq) || self.in_flight_seq == Some(final_seq) {
            self.in_flight_seq = None;
        }
        if self.pending_seq == Some(expected_seq) || self.pending_seq == Some(final_seq) {
            self.pending_seq = None;
        }
    }

    /// Called when `WM_CLIPBOARDUPDATE` arrives for `seq`.
    /// Returns `true` iff a capture/retry task should be launched for `seq`.
    pub fn begin_update(&mut self, seq: u32) -> bool {
        if self.committed_seq == Some(seq) || self.in_flight_seq == Some(seq) {
            return false;
        }
        self.in_flight_seq = Some(seq);
        if self.pending_seq == Some(seq) {
            self.pending_seq = None;
        }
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
                self.exhausted_seq = None;
                if self.last_self_write_seq != Some(seq) {
                    self.last_self_write_seq = None;
                }
                if self.in_flight_seq == Some(seq) {
                    self.in_flight_seq = None;
                }
                if self.pending_seq == Some(seq) {
                    self.pending_seq = None;
                }
                NextRetryStep::Done
            }
            AttemptOutcome::TransientContention => {
                if self.committed_seq == Some(seq) || self.in_flight_seq != Some(seq) {
                    return NextRetryStep::Done;
                }
                // If a newer clipboard update already arrived while this revision was contended,
                // follow it immediately instead of wasting backoff sleeping on an obsolete seq.
                if let Some(newer) = self.pending_seq.take() {
                    if newer != seq && self.committed_seq != Some(newer) {
                        self.in_flight_seq = Some(newer);
                        return NextRetryStep::FollowRevision {
                            seq: newer,
                            delay: DEFAULT_INITIAL_COALESCE,
                        };
                    }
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
                    self.exhausted_seq = Some(seq);
                    NextRetryStep::Exhausted
                }
            }
            AttemptOutcome::Superseded { observed_seq } => {
                if self.in_flight_seq == Some(seq) {
                    self.in_flight_seq = None;
                }
                if self.pending_seq == Some(observed_seq) {
                    self.pending_seq = None;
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
        assert_eq!(tracker.exhausted_seq(), Some(7));
        assert!(tracker.is_settled(7));
        assert_eq!(tracker.settled_seq(), Some(7));
        assert_eq!(tracker.in_flight_seq(), None);
        // If OS later sends another update for rev 7 after app unlocks, we can retry it
        assert!(tracker.begin_update(7));
    }

    #[test]
    fn self_write_suppresses_recapture_for_written_sequence() {
        let mut tracker = WindowsRevisionTracker::new(20, 3);
        assert_eq!(tracker.last_self_write_seq(), None);
        assert!(!tracker.has_pending_or_in_flight());
        tracker.mark_self_write(21);
        assert_eq!(tracker.committed_seq(), Some(21));
        assert_eq!(tracker.last_self_write_seq(), Some(21));
        assert!(!tracker.begin_update(21));
        assert!(tracker.begin_update(22));
        assert!(tracker.has_pending_or_in_flight());
        tracker.complete_revision(22, 22);
        assert_eq!(tracker.last_self_write_seq(), None);
        assert!(!tracker.has_pending_or_in_flight());
    }

    #[test]
    fn queue_update_coalesces_bursts_and_complete_revision_commits_delayed_render_seq() {
        let mut tracker = WindowsRevisionTracker::new(50, 3);
        assert!(!tracker.queue_update(50));

        // Burst of Explorer updates before worker claims -> coalesces to latest seq (52)
        assert!(tracker.queue_update(51));
        assert!(tracker.queue_update(52));
        assert!(!tracker.queue_update(52));
        assert_eq!(tracker.pending_seq(), Some(52));

        assert_eq!(tracker.take_pending(), Some(52));
        assert_eq!(tracker.in_flight_seq(), Some(52));
        assert_eq!(tracker.pending_seq(), None);

        // Delayed OLE render bumped seq from 52 -> 53 while reading under the same owner,
        // and WM_CLIPBOARDUPDATE(53) arrived while finishing:
        assert!(tracker.queue_update(53));
        tracker.complete_revision(52, 53);
        assert_eq!(tracker.committed_seq(), Some(53));
        assert_eq!(tracker.in_flight_seq(), None);
        assert_eq!(tracker.pending_seq(), None);
        assert_eq!(tracker.take_pending(), None);
    }

    #[test]
    fn transient_contention_fast_forwards_when_newer_pending_revision_already_queued() {
        let mut tracker = WindowsRevisionTracker::new(70, 5);
        assert!(tracker.queue_update(71));
        assert_eq!(tracker.take_pending(), Some(71));

        // While attempt 0 on seq 71 hits OpenClipboard contention, seq 72 arrives.
        assert!(tracker.queue_update(72));
        let step = tracker.finish_attempt(71, 0, AttemptOutcome::TransientContention);
        assert_eq!(
            step,
            NextRetryStep::FollowRevision {
                seq: 72,
                delay: DEFAULT_INITIAL_COALESCE,
            }
        );
        assert_eq!(tracker.in_flight_seq(), Some(72));
        assert_eq!(tracker.pending_seq(), None);
        assert_eq!(tracker.committed_seq(), Some(70));
    }
}
