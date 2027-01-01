//! The end of a device reset, a bit the device sets or clears by itself, and the devices that never answered one.

// Each driver takes the file as a module and uses a part of it.
#![allow(dead_code)]

use core::sync::atomic::{AtomicU32, AtomicU8, Ordering::Relaxed};

/// Polls before a device counts as lost.
pub const POLL_LIMIT: u32 = 1_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Device {
    JpegDecoder = 0,
    Warp = 1,
    CopyEngine = 2,
    /// With the resampler.
    StillProcessor = 3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
#[must_use]
pub enum Reset {
    Ready = 0,
    Lost = 1,
}

/// One byte per `Device`, 1 for a device that is lost until the next start. The shot reads all four as one word.
#[cfg(target_os = "none")]
fn lost_devices() -> &'static [AtomicU8; 4] {
    const UNCACHED: usize = 0x4000_0000;
    unsafe extern "C" {
        #[link_name = "xm1_lost_devices"]
        static LOST: [AtomicU8; 4];
    }
    // SAFETY: the link gives the word a place in the image, whose uncached alias lies `UNCACHED` higher.
    unsafe { &*((&raw const LOST as usize | UNCACHED) as *const [AtomicU8; 4]) }
}

#[cfg(not(target_os = "none"))]
fn lost_devices() -> &'static [AtomicU8; 4] {
    static LOST: [AtomicU8; 4] = [const { AtomicU8::new(0) }; 4];
    &LOST
}

impl Device {
    pub fn lost(self) -> bool {
        lost_devices()[self as usize].load(Relaxed) != 0
    }

    fn lose(self) {
        lost_devices()[self as usize].store(1, Relaxed);
    }
}

/// Read from the camera after a session.
#[repr(C)]
pub struct ResetRecord {
    /// `POLL_LIMIT` when this driver lost the device.
    highest_polls: AtomicU32,
    refused: AtomicU32,
    refusals: AtomicU32,
}

impl ResetRecord {
    pub const fn new() -> Self {
        Self { highest_polls: AtomicU32::new(0), refused: AtomicU32::new(0), refusals: AtomicU32::new(0) }
    }

    /// Runs on a task with interrupts enabled: the wait can take the whole limit.
    pub fn wait(&self, device: Device, mut answered: impl FnMut() -> bool) -> Reset {
        if device.lost() {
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
        device.lose();
        Reset::Lost
    }

    /// Begins an operation, before its configuration.
    pub fn admit(&self) {
        self.refused.store(0, Relaxed);
    }

    /// Marks the operation as one the device must not start.
    pub fn refuse(&self) {
        self.refused.store(1, Relaxed);
        self.refusals.fetch_add(1, Relaxed);
    }

    /// Whether the operation was refused. The device then never interrupts.
    pub fn refused(&self) -> bool {
        self.refused.load(Relaxed) != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_that_answers_on_the_last_poll_is_kept() {
        let mut left = POLL_LIMIT;
        assert_eq!(ResetRecord::new().wait(Device::CopyEngine, || { left -= 1; left == 0 }), Reset::Ready);
        assert!(!Device::CopyEngine.lost());
    }

    #[test]
    fn a_silent_device_is_lost_for_every_driver_and_no_other_device_is() {
        assert_eq!(ResetRecord::new().wait(Device::Warp, || false), Reset::Lost);
        assert_eq!(ResetRecord::new().wait(Device::Warp, || true), Reset::Lost);
        assert_eq!(ResetRecord::new().wait(Device::JpegDecoder, || true), Reset::Ready);
    }

    #[test]
    fn a_refusal_ends_with_the_next_operation() {
        let record = ResetRecord::new();
        record.refuse();
        assert!(record.refused());
        record.admit();
        assert!(!record.refused());
    }
}
