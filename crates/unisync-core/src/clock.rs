use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use unisync_protocol::{DeviceId, HlcTimestamp};

/// Maximum forward clock drift (60 s) accepted from a remote peer's HLC timestamp.
/// Protects local causal clocks from being jumped years into the future by a misconfigured
/// or hostile peer while preserving strict causality under realistic LAN/NTP clock skew.
pub const MAX_REMOTE_CLOCK_DRIFT_MS: u64 = 60_000;

/// Monotonic Hybrid Logical Clock (HLC) providing strict causal total ordering
/// across all devices in the Signed Device Circle even under wall-clock skew.
#[derive(Debug)]
pub struct HlcClock {
    node_id: DeviceId,
    state: Mutex<(u64, u32)>,
}

impl HlcClock {
    pub fn new(node_id: DeviceId) -> Self {
        Self {
            node_id,
            state: Mutex::new((now_unix_ms(), 0)),
        }
    }

    pub fn with_initial(node_id: DeviceId, last_physical_ms: u64, last_logical: u32) -> Self {
        Self {
            node_id,
            state: Mutex::new((last_physical_ms, last_logical)),
        }
    }

    /// Generates a strictly increasing local timestamp.
    pub fn tick(&self) -> HlcTimestamp {
        let mut guard = self.state.lock().expect("hlc mutex poisoned");
        let physical = now_unix_ms();
        if physical > guard.0 {
            guard.0 = physical;
            guard.1 = 0;
        } else if guard.1 == u32::MAX {
            guard.0 = guard.0.saturating_add(1);
            guard.1 = 0;
        } else {
            guard.1 += 1;
        }
        HlcTimestamp::new(guard.0, guard.1, self.node_id)
    }

    /// Advances the local clock upon receiving a remote timestamp so future local
    /// events are causally ordered strictly after `remote` (bounded by
    /// `MAX_REMOTE_CLOCK_DRIFT_MS` ahead of local wall time).
    pub fn observe(&self, remote: HlcTimestamp) -> HlcTimestamp {
        let mut guard = self.state.lock().expect("hlc mutex poisoned");
        let physical = now_unix_ms();
        let max_allowed_phys = physical.saturating_add(MAX_REMOTE_CLOCK_DRIFT_MS);
        let clamped_remote = remote.physical_ms > max_allowed_phys;
        let bounded_remote_phys = remote.physical_ms.min(max_allowed_phys);

        let mut max_phys = physical.max(guard.0).max(bounded_remote_phys);
        let mut next_logical = if !clamped_remote
            && max_phys == guard.0
            && max_phys == bounded_remote_phys
        {
            match guard.1.max(remote.logical).checked_add(1) {
                Some(n) => n,
                None => {
                    max_phys = max_phys.saturating_add(1);
                    0
                }
            }
        } else if max_phys == guard.0 {
            match guard.1.checked_add(1) {
                Some(n) => n,
                None => {
                    max_phys = max_phys.saturating_add(1);
                    0
                }
            }
        } else if !clamped_remote && max_phys == bounded_remote_phys {
            match remote.logical.checked_add(1) {
                Some(n) => n,
                None => {
                    max_phys = max_phys.saturating_add(1);
                    0
                }
            }
        } else {
            0
        };

        // Ensure strict monotonicity even if a clamped remote landed on the same millisecond.
        if (max_phys, next_logical) <= (guard.0, guard.1) {
            if guard.1 == u32::MAX {
                max_phys = guard.0.saturating_add(1);
                next_logical = 0;
            } else {
                max_phys = guard.0;
                next_logical = guard.1 + 1;
            }
        }

        guard.0 = max_phys;
        guard.1 = next_logical;
        HlcTimestamp::new(guard.0, guard.1, self.node_id)
    }
}

pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hlc_strictly_monotonic_and_causal() {
        let dev_a = DeviceId([1u8; 16]);
        let dev_b = DeviceId([2u8; 16]);
        let clock_a = HlcClock::new(dev_a);
        let t1 = clock_a.tick();
        let t2 = clock_a.tick();
        assert!(t2 > t1);

        // Simulate an honest peer with a clock 30 seconds ahead (within +60s drift window)
        let honest_future = HlcTimestamp::new(t2.physical_ms + 30_000, 5, dev_b);
        let after = clock_a.observe(honest_future);
        assert!(after > honest_future);
        let t3 = clock_a.tick();
        assert!(t3 > after);
    }

    #[test]
    fn hlc_clamps_excessive_remote_forward_drift_and_handles_logical_overflow() {
        let dev_a = DeviceId([1u8; 16]);
        let dev_b = DeviceId([2u8; 16]);
        let clock_a = HlcClock::new(dev_a);
        let base = clock_a.tick();

        // Peer claiming to be 10 minutes in the future is clamped to <= now + 60s.
        let far_future = HlcTimestamp::new(base.physical_ms + 600_000, 99, dev_b);
        let after_far = clock_a.observe(far_future);
        assert!(after_far > base);
        assert!(after_far.physical_ms <= now_unix_ms() + MAX_REMOTE_CLOCK_DRIFT_MS + 100);
        assert!(after_far.physical_ms < far_future.physical_ms);

        // Hostile peer sending u64::MAX / u32::MAX cannot poison local clock.
        let hostile = HlcTimestamp::new(u64::MAX, u32::MAX, dev_b);
        let after_hostile = clock_a.observe(hostile);
        assert!(after_hostile > after_far);
        assert!(after_hostile.physical_ms <= now_unix_ms() + MAX_REMOTE_CLOCK_DRIFT_MS + 100);

        // Logical counter at u32::MAX rolls over physical_ms without stalling monotonicity.
        let near_overflow = HlcClock::with_initial(dev_a, now_unix_ms() + 10_000, u32::MAX);
        let rolled = near_overflow.tick();
        assert_eq!(rolled.logical, 0);
        let next = near_overflow.tick();
        assert!(next > rolled);
    }
}
