//! Reset handshake of the development devices, where a control bit is written 0 and the device sets it, and the operations they refuse.

use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

use super::shared::Address32;

/// Polls before a device counts as lost.
const POLL_LIMIT: u32 = 1_000_000;
/// Polls in an interrupt, where nothing else runs meanwhile.
const INTERRUPT_POLL_LIMIT: u32 = 1_000;

#[derive(Clone, Copy)]
pub(super) enum ResetLine { StillSecondary, StillPrimary, Warp, Resample, Copy, CropFilter, Strips, Calibration }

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
    pub(super) fn wait(&self, answered: impl FnMut() -> bool) -> Reset { self.wait_at_most(POLL_LIMIT, answered) }

    fn wait_at_most(&self, limit: u32, mut answered: impl FnMut() -> bool) -> Reset {
        if self.lost.load(Relaxed) != 0 { return Reset::Lost; }
        let mut polls = 1;
        while !answered() {
            if polls == limit {
                self.lost.store(1, Relaxed);
                self.highest_polls.store(limit, Relaxed);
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
static xm1_develop_reset_records: [ResetRecord; 8] = [const { ResetRecord::new() }; 8];

/// A device whose completion a task waits for.
#[derive(Clone, Copy)]
#[repr(usize)]
pub(super) enum Awaited { Still, Warp, Resample, Copy, Crop, Scale, Strips, Conversion, Dma, Calibration, Encoder }

/// The longest wait for a completion. Body B takes 0.48 s for a JPEG from the raw frame to the closed file (ST1).
const COMPLETION_LIMIT_MS: i32 = 5_000;
const TIMED_OUT: i32 = -50;
/// The event with which an operation is told to end without a result.
pub(super) const CANCELLED: u32 = 0x20;

/// Indexed by `Awaited`: 1 for a device that did not complete in time. It stays so until the camera starts again.
#[unsafe(no_mangle)]
static xm1_develop_silent_devices: [AtomicU32; 11] = [const { AtomicU32::new(0) }; 11];

unsafe extern "C" {
    fn xm1_pipeline_image_wait_all(mask: u32, events: *mut u32, timeout: i32) -> i32;
}

impl Awaited {
    /// Must not be started any more.
    pub(super) fn silent(self) -> bool { xm1_develop_silent_devices[self as usize].load(Relaxed) != 0 }

    pub(super) fn silence(self) { xm1_develop_silent_devices[self as usize].store(1, Relaxed); }

    /// The events of `mask` that came, or [`CANCELLED`] from a device that is silent.
    pub(super) unsafe fn completion(self, mask: u32) -> u32 {
        if self.silent() { return CANCELLED; }
        let mut events = 0;
        if unsafe { xm1_pipeline_image_wait_all(mask, &mut events, COMPLETION_LIMIT_MS) } == TIMED_OUT {
            self.silence();
            return CANCELLED;
        }
        events
    }
}

/// Copies into a picture's files have no answer of their own.
pub(crate) fn copies_are_complete() -> bool { !Awaited::Dma.silent() }

pub(crate) fn any_device_lost() -> bool {
    xm1_develop_reset_records.iter().any(|record| record.lost.load(Relaxed) != 0)
        || xm1_develop_silent_devices.iter().any(|silent| silent.load(Relaxed) != 0)
}

impl ResetLine {
    fn control(self) -> (Address32, u32) {
        match self {
            Self::StillSecondary => (Address32(0xfff40000), 1 << 16),
            Self::StillPrimary => (Address32(0xfff40000), 1),
            Self::Warp => (Address32(0xfff65000), 1 << 16),
            Self::Resample => (Address32(0xfff20000), 1),
            Self::Copy => (Address32(0xfff6f000), 1 << 16),
            Self::CropFilter => (Address32(0xfff43000), 1),
            Self::Strips => (Address32(0xfff48000), 1),
            Self::Calibration => (Address32(0xfff1a000), 1 << 16),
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

    pub(super) unsafe fn reset_in_interrupt(self) -> Reset {
        let (control, bit) = self.control();
        unsafe { self.begin() };
        self.record().wait_at_most(INTERRUPT_POLL_LIMIT, || unsafe { control.word() } & bit != 0)
    }
}
