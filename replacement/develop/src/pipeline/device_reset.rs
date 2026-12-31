//! Reset handshake of the development devices, where a control bit is written 0 and the device sets it, and the operations they refuse.

use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

use super::shared::Address32;

/// Polls before a device counts as lost.
const POLL_LIMIT: u32 = 1_000_000;

#[derive(Clone, Copy)]
pub(super) enum ResetLine { StillSecondary, StillPrimary, Warp, Resample, Copy }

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
    refused: AtomicU32,
    refusals: AtomicU32,
}

impl ResetRecord {
    pub(super) const fn new() -> Self { Self { highest_polls: AtomicU32::new(0), lost: AtomicU32::new(0), refused: AtomicU32::new(0), refusals: AtomicU32::new(0) } }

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

    pub(super) fn admit(&self) { self.refused.store(0, Relaxed); }

    pub(super) fn refuse(&self) {
        self.refused.store(1, Relaxed);
        self.refusals.store(self.refusals.load(Relaxed).wrapping_add(1), Relaxed);
    }

    pub(super) fn refused(&self) -> bool { self.refused.load(Relaxed) != 0 }
}

/// Indexed by `ResetLine`; read from the camera after a session.
#[unsafe(no_mangle)]
static xm1_develop_reset_records: [ResetRecord; 5] = [const { ResetRecord::new() }; 5];

impl ResetLine {
    fn control(self) -> (Address32, u32) {
        match self {
            Self::StillSecondary => (Address32(0xfff40000), 1 << 16),
            Self::StillPrimary => (Address32(0xfff40000), 1),
            Self::Warp => (Address32(0xfff65000), 1 << 16),
            Self::Resample => (Address32(0xfff20000), 1),
            Self::Copy => (Address32(0xfff6f000), 1 << 16),
        }
    }

    fn record(self) -> &'static ResetRecord { &xm1_develop_reset_records[self as usize] }

    /// Begins an operation, before its configuration.
    pub(super) fn admit(self) { self.record().admit(); }

    /// Marks the operation as one the device must not start: its configuration is invalid or its interrupt is taken. Stock stops here for good.
    pub(super) fn refuse(self) { self.record().refuse(); }

    /// Whether the operation was refused. The device then never interrupts.
    pub(super) fn refused(self) -> bool { self.record().refused() }

    pub(super) unsafe fn begin(self) {
        let (control, bit) = self.control();
        unsafe { control.write_word(control.word() & !bit) };
    }

    /// Runs on a task, with interrupts enabled and the critical pair not held.
    pub(super) unsafe fn reset(self) -> Reset {
        let (control, bit) = self.control();
        unsafe { self.begin() };
        self.record().wait(|| unsafe { control.word() } & bit != 0)
    }
}
