use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use unisync_protocol::{DeviceId, HlcTimestamp};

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
        } else {
            guard.1 = guard.1.saturating_add(1);
        }
        HlcTimestamp::new(guard.0, guard.1, self.node_id)
    }

    /// Advances the local clock upon receiving a remote timestamp so future local
    /// events are causally ordered strictly after `remote`.
    pub fn observe(&self, remote: HlcTimestamp) -> HlcTimestamp {
        let mut guard = self.state.lock().expect("hlc mutex poisoned");
        let physical = now_unix_ms();
        let max_phys = physical.max(guard.0).max(remote.physical_ms);
        let next_logical = if max_phys == guard.0 && max_phys == remote.physical_ms {
            guard.1.max(remote.logical).saturating_add(1)
        } else if max_phys == guard.0 {
            guard.1.saturating_add(1)
        } else if max_phys == remote.physical_ms {
            remote.logical.saturating_add(1)
        } else {
            0
        };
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

        // Simulate a peer with a clock 10 minutes ahead
        let future_remote = HlcTimestamp::new(t2.physical_ms + 600_000, 5, dev_b);
        let after = clock_a.observe(future_remote);
        assert!(after > future_remote);
        let t3 = clock_a.tick();
        assert!(t3 > after);
    }
}
