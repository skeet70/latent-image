use core::ptr::{copy_nonoverlapping, write_volatile};

use crate::calibration_slice::{FlashOffset, Medium, Slice, Window};
use crate::nand::dma_read::{AdmissionError, ByteCount, CleanupError, LowerStatus, Phase, PrimaryError};
use crate::resident_selection::{IndexedCommand, StorageFailure};
use crate::resident_transactions::Boundary;
use crate::timeout;
use crate::Retention;

const SCRATCH: u32 = 0x0091_a760;
#[repr(transparent)]
#[derive(Clone, Copy)]
struct Semaphore(u32);
const SCRATCH_SEMAPHORE: Semaphore = Semaphore(38);
const SCRATCH_BLOCK: *mut u32 = 0x0082_87f8 as *mut u32;
pub(super) const CACHE_BASE: u32 = 0x41ac_d800;
pub(super) const TEMPLATE_START: u32 = 0x3000;
pub(super) const TEMPLATE_BYTES: u32 = 0x3f000;

#[derive(Clone, Copy)]
pub(super) enum Target { Scratch, Direct(u32) }

impl Target {
    pub(super) const fn address(self) -> u32 {
        match self { Self::Scratch => SCRATCH, Self::Direct(address) => address }
    }
}

extern "C" {
    fn xm1_loading_wait_calibration_scratch(semaphore: Semaphore, timeout: u32) -> i32;
    fn xm1_loading_signal_calibration_scratch(semaphore: Semaphore) -> i32;
    fn xm1_loading_read_profile_blocks(first: u32, count: u32, destination: *mut u8) -> i32;
}

impl IndexedCommand<'_> {
    pub(super) fn calibration_slice(&mut self, medium: Medium, offset: FlashOffset, bytes: ByteCount) -> i32 {
        let Some(slice) = Slice::admit(medium, offset, bytes, ByteCount::new(calibration_liveview::CACHE_SIZE)) else {
            self.remember(StorageFailure::new(PrimaryError::Admission(AdmissionError::BufferLength), Retention::Released));
            return -30;
        };
        slice.transfer(|window| match window {
            Window::Partial { first, within, offset, bytes } => self.calibration_cached(medium, first, within, CACHE_BASE + offset, bytes),
            Window::Whole { first, blocks, offset } => self.calibration_blocks(medium, first, blocks, Target::Direct(CACHE_BASE + offset)),
        })
    }

    fn calibration_cached(&mut self, medium: Medium, first: u32, within: u32, destination: u32, bytes: u32) -> i32 {
        let Some(units) = timeout::kernel_wait_budget(self.clock_now(), self.deadline()) else {
            self.remember(StorageFailure::new(PrimaryError::Deadline(Phase::ScratchAcquire), Retention::Released));
            return -3;
        };
        let acquired = self.transaction.observe(Boundary::ScratchAcquire, [SCRATCH_SEMAPHORE.0, units, 0], || {
            unsafe { xm1_loading_wait_calibration_scratch(SCRATCH_SEMAPHORE, units) as u32 }
        }) as i32;
        if let Some(error) = LowerStatus::new(acquired) {
            self.remember(StorageFailure::new(PrimaryError::Lower(error), Retention::Released));
            return acquired;
        }
        if !self.live() {
            self.remember(StorageFailure::new(PrimaryError::Deadline(Phase::ScratchAcquire), Retention::HeldQuiescent));
            self.scratch_release_failed(-3, CleanupError::Deadline(Phase::ScratchRelease));
            return -3;
        }
        unsafe { write_volatile(SCRATCH_BLOCK, first); }
        let raw = self.calibration_blocks(medium, first, 1, Target::Scratch);
        if self.has_retained_storage() { return raw; }
        if !self.live() {
            self.scratch_release_failed(raw, CleanupError::Deadline(Phase::ScratchRelease));
            return -3;
        }
        if raw == 0 && bytes != 0 {
            unsafe { copy_nonoverlapping((SCRATCH + within) as *const u8, destination as *mut u8, bytes as usize); }
        }
        if !self.live() {
            self.scratch_release_failed(raw, CleanupError::Deadline(Phase::ScratchRelease));
            return -3;
        }
        let released = self.transaction.observe(Boundary::ScratchRelease, [SCRATCH_SEMAPHORE.0, 0, 0], || {
            unsafe { xm1_loading_signal_calibration_scratch(SCRATCH_SEMAPHORE) as u32 }
        }) as i32;
        if let Some(status) = LowerStatus::new(released) {
            self.scratch_release_failed(raw, CleanupError::Lower { phase: Phase::ScratchRelease, status });
            return -255;
        }
        raw
    }

    fn calibration_blocks(&mut self, medium: Medium, first: u32, count: u32, target: Target) -> i32 {
        if !self.live() {
            self.remember(StorageFailure::new(PrimaryError::Deadline(Phase::Classify), Retention::Released));
            return -3;
        }
        match medium {
            Medium::Profile => {
                let destination = target.address();
                self.transaction.observe(Boundary::ProfileBlocks, [first, count, destination], || {
                    unsafe { xm1_loading_read_profile_blocks(first, count, destination as *mut u8) as u32 }
                }) as i32
            }
            Medium::Template => unsafe { self.read_template_blocks(first, count, target) },
        }
    }
}
