//! Reset handshake of the development devices: a control bit is written 0 and the device sets it.

use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

use super::shared::Address32;

/// Polls before a device counts as lost.
const POLL_LIMIT: u32 = 1_000_000;

#[derive(Clone, Copy)]
pub(super) enum ResetLine { StillSecondary, StillPrimary, Warp, Resample }

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
#[must_use]
pub(super) enum Reset { Ready = 0, Lost = 1 }

/// What a still processor picture made of strips needs after a completion.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
pub(super) enum SensorProgress { Finished = 0, Running = 1, Lost = 2 }

pub(super) struct ResetRecord {
    pub(super) highest_polls: AtomicU32,
    lost: AtomicU32,
}

impl ResetRecord {
    pub(super) const fn new() -> Self { Self { highest_polls: AtomicU32::new(0), lost: AtomicU32::new(0) } }

    /// A lost device stays lost until the camera starts again.
    pub(super) fn wait(&self, mut answered: impl FnMut() -> bool) -> Reset {
        if self.lost.load(Relaxed) != 0 { return Reset::Lost; }
        let mut polls = 1;
        while !answered() {
            if polls == POLL_LIMIT {
                self.lost.store(1, Relaxed);
                self.highest_polls.store(POLL_LIMIT, Relaxed);
                return Reset::Lost;
            }
            polls += 1;
            core::hint::spin_loop();
        }
        if polls > self.highest_polls.load(Relaxed) { self.highest_polls.store(polls, Relaxed); }
        Reset::Ready
    }
}

/// Indexed by `ResetLine`; read from the camera after a session.
#[unsafe(no_mangle)]
static xm1_develop_reset_records: [ResetRecord; 4] = [const { ResetRecord::new() }; 4];

impl ResetLine {
    fn control(self) -> (Address32, u32) {
        match self {
            Self::StillSecondary => (Address32(0xfff40000), 1 << 16),
            Self::StillPrimary => (Address32(0xfff40000), 1),
            Self::Warp => (Address32(0xfff65000), 1 << 16),
            Self::Resample => (Address32(0xfff20000), 1),
        }
    }

    pub(super) unsafe fn begin(self) {
        let (control, bit) = self.control();
        unsafe { control.write_word(control.word() & !bit) };
    }

    /// Runs on a task, with interrupts enabled and the critical pair not held.
    pub(super) unsafe fn reset(self) -> Reset {
        let (control, bit) = self.control();
        unsafe { self.begin() };
        xm1_develop_reset_records[self as usize].wait(|| unsafe { control.word() } & bit != 0)
    }
}
