//! The end of a device reset: a bit the device sets or clears by itself.

use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

/// Polls before a device counts as lost.
const POLL_LIMIT: u32 = 1_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
#[must_use]
pub enum Reset {
    Ready = 0,
    Lost = 1,
}

/// Read from the camera after a session.
#[repr(C)]
pub struct ResetRecord {
    highest_polls: AtomicU32,
    lost: AtomicU32,
}

impl ResetRecord {
    pub const fn new() -> Self {
        Self { highest_polls: AtomicU32::new(0), lost: AtomicU32::new(0) }
    }

    pub fn lost(&self) -> bool {
        self.lost.load(Relaxed) != 0
    }

    /// A lost device stays lost until the camera starts again.
    pub fn wait(&self, mut answered: impl FnMut() -> bool) -> Reset {
        if self.lost() {
            return Reset::Lost;
        }
        for polls in 1..=POLL_LIMIT {
            if answered() {
                self.highest_polls.fetch_max(polls, Relaxed);
                return Reset::Ready;
            }
            core::hint::spin_loop();
        }
        self.highest_polls.store(POLL_LIMIT, Relaxed);
        self.lost.store(1, Relaxed);
        Reset::Lost
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slow_device_is_waited_for_and_a_silent_one_is_lost_for_good() {
        let record = ResetRecord::new();
        let mut left = POLL_LIMIT;
        assert_eq!(record.wait(|| { left -= 1; left == 0 }), Reset::Ready);
        assert_eq!(record.wait(|| false), Reset::Lost);
        assert_eq!(record.wait(|| true), Reset::Lost);
    }
}
