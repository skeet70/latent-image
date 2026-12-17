use core::{slice, sync::atomic::{AtomicI32, AtomicU32, Ordering}};
use xm1_image5_decoder::{self as decoder, DecoderFailure, Destination, RemainingCounts, Source};

use crate::{LoadedProof, Producer, ProducerCompletion, Retention};
use crate::delegated::{self, DelegatedPorts, Release};
use crate::bss::{self, Bss, FillPorts};
use crate::protocol::{CommandKind, Request};
use crate::nand::{PhysicalBlock, BLOCK_BYTES};
use crate::nand::dma_native::{
    ClockBinding, DrainContract, KernelLeafContract, NandReadPorts, ProgressSink,
};
use crate::nand::dma_read::{
    AdmissionError, BlockCount, ByteCount, CleanupError, Deadline, DmaDestination, DmaReadOwner, Failure,
    LowerStatus, Phase, PrimaryError, ReadOutcome, ReadPlan, ReadReport, SkipBudget,
};

/// Segment-table ids the stock producers pass to `0x657114`: image5 producer
/// `0x6a96c0` uses 5, plain producer `0x6a9844` uses 6.
const SEGMENT_IMAGE5: u32 = 5;
const SEGMENT_PLAIN: u32 = 6;
const IMAGE5_STAGING: u32 = 0x43e4_0000;
const IMAGE5_STAGING_BYTES: usize = 0x2e_0000;
const IMAGE5_DESTINATION: u32 = 0x00bf_1a00;
const IMAGE5_BYTES: u32 = 0x4f_1e60;
const IMAGE5_BSS: u32 = 0x0146_0000;
const IMAGE5_BSS_BYTES: u32 = 0x2b_be40;
const IMAGE5_FLASH_OFFSET: u32 = 0x2c_0000;
const IMAGE5_FLASH_BYTES: u32 = 0x2e_0000;
const PLAIN_DESTINATION: u32 = 0x0110_0000;
const PLAIN_BYTES: usize = 0x36_0000;
const PLAIN_FLASH_OFFSET: u32 = 0x5a_0000;
pub(super) const PLAIN_FLASH_BYTES: u32 = 0x36_0000;
const PLAIN_HIGH_WATER: *mut u32 = 0x0091_4834 as *mut u32;
const OVERLAY_LOADED: u16 = 0x6f00;
const PROGRESS_MARK: u32 = 0x1111;

#[repr(C)]
struct Segment {
    kind: i32,
    destination: u32,
    bytes: u32,
    bss: u32,
    bss_bytes: u32,
    flash_offset: u32,
    flash_bytes: u32,
}

#[repr(C)]
struct Extents { entries: *const OverlayExtent, destination: u32, bytes: u32 }

#[repr(C)]
struct OverlayExtent {
    id: u32,
    start: u32,
    bytes: u32,
    reserved: u32,
    ready: u32,
    resource: u32,
}

#[repr(C)]
struct NoticeResult { bytes: AtomicU32, status: AtomicI32 }

#[no_mangle]
static XM1_LOADING_PLAIN_NOTICE: NoticeResult = NoticeResult { bytes: AtomicU32::new(0), status: AtomicI32::new(0) };

#[no_mangle]
static XM1_LOADING_PLAIN_FINAL_OFFER: AtomicU32 = AtomicU32::new(0);

#[cfg(loading_startup_publication)]
pub(super) fn final_notice_status() -> Option<i32> {
    (XM1_LOADING_PLAIN_NOTICE.bytes.load(Ordering::Acquire) == PLAIN_FLASH_BYTES)
        .then(|| XM1_LOADING_PLAIN_NOTICE.status.load(Ordering::Relaxed))
}

pub(super) unsafe fn ready_extent_mask() -> u32 {
    unsafe {
        let entries = (*xm1_loading_extents()).entries;
        let mut ready = 0;
        for index in 0..3 {
            let extent = entries.add(index);
            ready |= u32::from(core::ptr::addr_of!((*extent).ready).read_volatile() != 0) << index;
        }
        ready
    }
}

extern "C" {
    fn xm1_loading_segment(id: u32) -> *const Segment;
    fn xm1_loading_extents() -> *const Extents;
    fn xm1_loading_mode() -> u32;
    fn xm1_loading_progress_trace(first: u32, second: u32);
    fn xm1_loading_overlay_notice(kind: u16, bytes: u32, data: *const u32) -> i32;
    fn xm1_loading_take(resource: u32, timeout: u32) -> i32;
    fn xm1_loading_give(resource: u32) -> i32;
    fn xm1_loading_delay(ticks: u32) -> i32;
    fn xm1_loading_cache(start: u32, bytes: u32);

    fn xm1_loading_action1() -> i32;
    fn xm1_loading_action2() -> i32;
    fn xm1_loading_section3() -> i32;
    fn xm1_loading_selected(index: u32) -> i32;
    fn xm1_loading_region(index: u32) -> i32;
    fn xm1_loading_initialize_storage() -> i32;
    fn xm1_loading_register_completion(kind: i32, release: unsafe extern "C" fn(i32)) -> i32;
    fn xm1_loading_release_task(maintenance_needed: i32);
    fn xm1_loading_sleep() -> i32;
    fn xm1_loading_auxiliary(selection: u32) -> i32;
}

struct NativeFill;

impl FillPorts for NativeFill {
    fn zero(&mut self, range: Bss) {
        unsafe { core::ptr::write_bytes(range.base as *mut u8, 0, range.bytes as usize) }
    }

    fn publish(&mut self) {
        unsafe {
            core::arch::asm!("dsb sy", options(nostack, preserves_flags));
            xm1_loading_cache(0, 0);
            core::arch::asm!("dsb sy", options(nostack, preserves_flags));
        }
    }
}

struct NativeDelegated;

impl DelegatedPorts for NativeDelegated {
    fn action1(&mut self) -> i32 { unsafe { xm1_loading_action1() } }
    fn action2(&mut self) -> i32 { unsafe { xm1_loading_action2() } }
    fn section3(&mut self) -> i32 { unsafe { xm1_loading_section3() } }
    fn selected_region(&mut self, index: u32) -> i32 { unsafe { xm1_loading_selected(index) } }
    fn overlay(&mut self, index: u32) -> i32 { unsafe { xm1_loading_region(index) } }
    fn copy_extended_storage(&mut self) -> i32 { unsafe { xm1_loading_initialize_storage() } }
    fn register_release(&mut self, kind: i32, release: Release) -> i32 {
        let release = match release { Release::LoaderTask => xm1_loading_release_task };
        unsafe { xm1_loading_register_completion(kind, release) }
    }
    fn await_release(&mut self) -> i32 { unsafe { xm1_loading_sleep() } }
    fn auxiliary(&mut self, selection: u32) -> i32 { unsafe { xm1_loading_auxiliary(selection) } }
}

pub struct NativeDestination { address: u32, bytes: usize }

impl AsMut<[u8]> for NativeDestination {
    fn as_mut(&mut self) -> &mut [u8] {
        unsafe { slice::from_raw_parts_mut(self.address as *mut u8, self.bytes) }
    }
}

unsafe impl DmaDestination for NativeDestination {}

// Task95 can publish ready words between reports.
#[inline(never)]
#[no_mangle]
unsafe extern "C" fn xm1_loading_report_plain_prefix(bytes: u32) {
    unsafe {
        if bytes <= PLAIN_HIGH_WATER.read_volatile() { return; }
        PLAIN_HIGH_WATER.write_volatile(bytes);
        let extents = &*xm1_loading_extents();
        let loaded = extents.destination.wrapping_add(bytes);
        for index in 0..3 {
            let extent = extents.entries.add(index);
            let id = core::ptr::addr_of!((*extent).id).read();
            if id == u32::MAX { return; }
            let ready = core::ptr::addr_of!((*extent).ready).read_volatile();
            let end = core::ptr::addr_of!((*extent).start).read().wrapping_add(core::ptr::addr_of!((*extent).bytes).read());
            if ready == 0 && end <= loaded {
                xm1_loading_progress_trace(id, PROGRESS_MARK);
                xm1_loading_progress_trace(loaded, bytes);
                if bytes == PLAIN_FLASH_BYTES {
                    XM1_LOADING_PLAIN_FINAL_OFFER.store(bytes, Ordering::Release);
                }
                let status = xm1_loading_overlay_notice(OVERLAY_LOADED, 4, &bytes);
                XM1_LOADING_PLAIN_NOTICE.status.store(status, Ordering::Relaxed);
                XM1_LOADING_PLAIN_NOTICE.bytes.store(bytes, Ordering::Release);
                return;
            }
        }
    }
}

unsafe fn plain_prefix(completed: ByteCount, _: Deadline, _: &ClockBinding) -> Result<(), PrimaryError> {
    unsafe { xm1_loading_report_plain_prefix(completed.get() as u32); }
    Ok(())
}

fn remaining(deadline: Deadline, clock: &ClockBinding) -> Option<RemainingCounts> {
    deadline.instant().count().checked_sub(clock.now().count()).and_then(RemainingCounts::new)
}

fn decoder_failure(error: DecoderFailure) -> PrimaryError {
    match error {
        DecoderFailure::Expired => PrimaryError::Deadline(Phase::Decoder),
        DecoderFailure::AlreadyOwned | DecoderFailure::Unproved => PrimaryError::Admission(AdmissionError::Retained),
        DecoderFailure::Kernel(code) => PrimaryError::Lower(LowerStatus::from_nonzero(code)),
    }
}

unsafe fn image5_prefix(completed: ByteCount, deadline: Deadline, clock: &ClockBinding) -> Result<(), PrimaryError> {
    unsafe { decoder::task60_feed(completed.get() as u32, &|| remaining(deadline, clock)) }.map_err(decoder_failure)
}

type Owner = DmaReadOwner<NandReadPorts, NativeDestination>;

enum Image5Mode { Decode, Skip }

struct Image5Failure {
    failure: Failure,
    report: ReadReport,
    retention: Retention,
}

pub struct NativeProducer {
    clock: &'static ClockBinding,
    nand: Owner,
}

impl NativeProducer {
    /// # Safety
    /// The selected drain contract is valid for this device. The canonical X-M1 1.50 segment
    /// table and fixed staging/backing ranges remain mapped for the lifetime of this producer.
    pub unsafe fn new(clock: &'static ClockBinding, drain: DrainContract) -> Self {
        let ports = unsafe { NandReadPorts::new(clock, drain, KernelLeafContract::UncontendedRunnableTask) };
        Self { clock, nand: DmaReadOwner::new(ports) }
    }

    fn failed(primary: PrimaryError, report: ReadReport, retention: Retention) -> ProducerCompletion {
        ProducerCompletion::Failed { failure: Failure::Primary { primary, cleanup: None }, report, retention }
    }

    fn report_zero() -> ReadReport {
        ReadReport { bytes: ByteCount::new(0), bad_blocks: BlockCount::new(0).unwrap() }
    }

    fn plan(first: u32, bytes: u32) -> Result<ReadPlan, AdmissionError> {
        if bytes == 0 || bytes & (BLOCK_BYTES - 1) != 0 { return Err(AdmissionError::Descriptor); }
        let first = PhysicalBlock::new(first).map_err(|_| AdmissionError::BlockRange)?;
        let blocks = BlockCount::new(bytes / BLOCK_BYTES).ok_or(AdmissionError::BlockRange)?;
        ReadPlan::new(first, blocks, SkipBudget::Unlimited)
    }

    fn plain_outcome(outcome: ReadOutcome<NativeDestination>) -> ProducerCompletion {
        match outcome {
            ReadOutcome::Success { report, .. } => ProducerCompletion::Loaded(unsafe { LoadedProof::from_validated_read(report) }),
            ReadOutcome::ReleasedFailure { report, failure, .. } => ProducerCompletion::Failed { failure, report, retention: Retention::Released },
            ReadOutcome::HeldQuiescent { report, failure } => ProducerCompletion::Failed { failure, report, retention: Retention::HeldQuiescent },
            ReadOutcome::UnprovedDma { report, failure } => ProducerCompletion::Failed { failure, report, retention: Retention::Unproved },
        }
    }

    fn plain_read(&mut self, request: Request, segment: &Segment, extents: &Extents) -> ProducerCompletion {
        if segment.flash_offset != PLAIN_FLASH_OFFSET || segment.flash_bytes != PLAIN_FLASH_BYTES
            || extents.destination != PLAIN_DESTINATION || extents.bytes as usize != PLAIN_BYTES
        {
            return Self::failed(PrimaryError::Admission(AdmissionError::Descriptor), Self::report_zero(), Retention::Released);
        }
        let plan = match Self::plan(PLAIN_FLASH_OFFSET / BLOCK_BYTES, PLAIN_FLASH_BYTES) {
            Ok(plan) => plan,
            Err(error) => return Self::failed(PrimaryError::Admission(error), Self::report_zero(), Retention::Released),
        };
        let destination = NativeDestination { address: PLAIN_DESTINATION, bytes: PLAIN_BYTES };
        let outcome = unsafe { self.nand.read_with_progress(plan, destination, request.deadline, ProgressSink::Consumer(plain_prefix)) };
        match outcome {
            ReadOutcome::Success { report, .. } => {
                unsafe { xm1_loading_report_plain_prefix(PLAIN_FLASH_BYTES); }
                ProducerCompletion::Loaded(unsafe { LoadedProof::from_validated_read(report) })
            }
            other => Self::plain_outcome(other),
        }
    }


    fn plain_skip(&mut self, request: Request, segment: &Segment) -> ProducerCompletion {
        if segment.flash_offset != PLAIN_FLASH_OFFSET || segment.flash_bytes != PLAIN_FLASH_BYTES {
            return Self::failed(PrimaryError::Admission(AdmissionError::Descriptor), Self::report_zero(), Retention::Released);
        }
        let blocks = segment.flash_bytes / BLOCK_BYTES;
        let mut first = false;
        let mut second = false;
        for resource in [0x24, 0x34] {
            loop {
                if self.clock.now() >= request.deadline.instant() {
                    return ProducerCompletion::Failed {
                        failure: Failure::Primary { primary: PrimaryError::Deadline(Phase::SkipResource), cleanup: None },
                        report: Self::report_zero(),
                        retention: if first || second { Retention::HeldQuiescent } else { Retention::Released },
                    };
                }
                match unsafe { xm1_loading_take(resource, 0) } {
                    0 => { if resource == 0x24 { first = true } else { second = true }; break; }
                    -50 => continue,
                    code => return Self::failed(PrimaryError::Lower(LowerStatus::new(code).unwrap()), Self::report_zero(), if first { Retention::HeldQuiescent } else { Retention::Released }),
                }
            }
        }
        let mut report = Self::report_zero();
        for completed in 1..=blocks {
            if self.clock.now() >= request.deadline.instant() {
                return ProducerCompletion::Failed {
                    failure: Failure::Primary { primary: PrimaryError::Deadline(Phase::SkipProgress), cleanup: None },
                    report, retention: Retention::HeldQuiescent,
                };
            }
            let delay = unsafe { xm1_loading_delay(14) };
            if delay != 0 {
                return ProducerCompletion::Failed {
                    failure: Failure::Primary { primary: PrimaryError::Lower(LowerStatus::new(delay).unwrap()), cleanup: None },
                    report, retention: Retention::HeldQuiescent,
                };
            }
            let bytes = completed as usize * BLOCK_BYTES as usize;
            unsafe { xm1_loading_report_plain_prefix(bytes as u32); }
            report.bytes = ByteCount::new(bytes);
        }
        if self.clock.now() >= request.deadline.instant() {
            return ProducerCompletion::Failed {
                failure: Failure::Primary { primary: PrimaryError::Deadline(Phase::SkipResource), cleanup: None },
                report, retention: Retention::HeldQuiescent,
            };
        }
        let release_second = unsafe { xm1_loading_give(0x34) };
        if release_second != 0 {
            return ProducerCompletion::Failed {
                failure: Failure::Cleanup(CleanupError::Lower { phase: Phase::SkipResource, status: LowerStatus::new(release_second).unwrap() }),
                report, retention: Retention::HeldQuiescent,
            };
        }
        second = false;
        if self.clock.now() >= request.deadline.instant() {
            return ProducerCompletion::Failed {
                failure: Failure::Primary { primary: PrimaryError::Deadline(Phase::SkipResource), cleanup: None },
                report, retention: Retention::HeldQuiescent,
            };
        }
        let release_first = unsafe { xm1_loading_give(0x24) };
        if release_first != 0 {
            return ProducerCompletion::Failed {
                failure: Failure::Cleanup(CleanupError::Lower { phase: Phase::SkipResource, status: LowerStatus::new(release_first).unwrap() }),
                report, retention: Retention::HeldQuiescent,
            };
        }
        first = false;
        unsafe { xm1_loading_report_plain_prefix(segment.flash_bytes); }
        let _ = (first, second);
        ProducerCompletion::Skipped(report)
    }

    fn image5(&mut self, request: Request, segment: &Segment) -> ProducerCompletion {
        if segment.destination != IMAGE5_DESTINATION || segment.bytes != IMAGE5_BYTES
            || segment.bss != IMAGE5_BSS || segment.bss_bytes != IMAGE5_BSS_BYTES
            || segment.flash_offset != IMAGE5_FLASH_OFFSET || segment.flash_bytes != IMAGE5_FLASH_BYTES
        {
            return Self::failed(PrimaryError::Admission(AdmissionError::Descriptor), Self::report_zero(), Retention::Released);
        }
        if self.clock.now() >= request.deadline.instant() {
            return Self::failed(PrimaryError::Deadline(Phase::Publication), Self::report_zero(), Retention::Released);
        }
        let plan = match Self::plan(IMAGE5_FLASH_OFFSET / BLOCK_BYTES, IMAGE5_FLASH_BYTES) {
            Ok(plan) => plan,
            Err(error) => return Self::failed(PrimaryError::Admission(error), Self::report_zero(), Retention::Released),
        };
        let destination = NativeDestination { address: IMAGE5_STAGING, bytes: IMAGE5_STAGING_BYTES };
        let bss = Bss { base: segment.bss, bytes: segment.bss_bytes };
        let image = self.image5_load(request, segment, plan, destination);
        let clear_error = CleanupError::Deadline(Phase::BssFill);
        let clear = || bss::clear(bss, &mut NativeFill, request.deadline, || self.clock.now());
        match image {
            Ok((mode, report)) => match (mode, clear()) {
                (Image5Mode::Decode, Ok(())) => ProducerCompletion::Loaded(unsafe { LoadedProof::from_validated_read(report) }),
                (Image5Mode::Skip, Ok(())) => ProducerCompletion::Skipped(report),
                (_, Err(_)) => ProducerCompletion::Failed { failure: Failure::Cleanup(clear_error), report, retention: Retention::Released },
            },
            Err(Image5Failure { mut failure, report, retention }) => {
                if retention != Retention::Unproved && clear().is_err() {
                    if let Failure::Primary { cleanup, .. } = &mut failure { cleanup.get_or_insert(clear_error); }
                }
                ProducerCompletion::Failed { failure, report, retention }
            }
        }
    }

    fn image5_load(&mut self, request: Request, segment: &Segment, plan: ReadPlan, destination: NativeDestination) -> Result<(Image5Mode, ReadReport), Image5Failure> {
        let mode = if unsafe { xm1_loading_mode() } != 0 { Image5Mode::Skip } else { Image5Mode::Decode };
        let clock = self.clock;
        let remaining = || remaining(request.deadline, clock);
        let progress = match mode {
            Image5Mode::Skip => ProgressSink::None,
            Image5Mode::Decode => {
                if let Err(error) = unsafe { decoder::task60_init(Destination(segment.destination), Source(IMAGE5_STAGING), &remaining) } {
                    return Err(Image5Failure {
                        failure: Failure::Primary { primary: decoder_failure(error), cleanup: None },
                        report: Self::report_zero(), retention: Retention::Unproved,
                    });
                }
                ProgressSink::Consumer(image5_prefix)
            }
        };
        let read = unsafe { self.nand.read_with_progress(plan, destination, request.deadline, progress) };
        let retention = |nand| match mode {
            Image5Mode::Decode => {
                unsafe { decoder::task60_quarantine(); }
                Retention::Unproved
            }
            Image5Mode::Skip => nand,
        };
        let report = match read {
            ReadOutcome::Success { report, .. } => report,
            ReadOutcome::ReleasedFailure { report, failure, .. } =>
                return Err(Image5Failure { failure, report, retention: retention(Retention::Released) }),
            ReadOutcome::HeldQuiescent { report, failure } =>
                return Err(Image5Failure { failure, report, retention: retention(Retention::HeldQuiescent) }),
            ReadOutcome::UnprovedDma { report, failure } =>
                return Err(Image5Failure { failure, report, retention: retention(Retention::Unproved) }),
        };
        if let Image5Mode::Decode = mode {
            if let Err(error) = unsafe { decoder::task60_finish(&remaining) } {
                return Err(Image5Failure {
                    failure: Failure::Primary { primary: decoder_failure(error), cleanup: None },
                    report, retention: Retention::Unproved,
                });
            }
        }
        Ok((mode, report))
    }

    fn delegated(&mut self, request: Request) -> ProducerCompletion {
        if self.clock.now() >= request.deadline.instant() {
            return Self::failed(PrimaryError::Deadline(Phase::Publication), Self::report_zero(), Retention::Released);
        }
        let status = delegated::run(request.kind, request.argument.0, &mut NativeDelegated);
        if status == 0 { ProducerCompletion::Delegated }
        else { Self::failed(PrimaryError::Lower(LowerStatus::new(status).unwrap()), Self::report_zero(), Retention::Released) }
    }
}

impl Producer for NativeProducer {
    fn execute(&mut self, request: Request) -> ProducerCompletion {
        match request.kind {
            CommandKind::Plain => {
                let segment = unsafe { xm1_loading_segment(SEGMENT_PLAIN).as_ref() };
                let extents = unsafe { xm1_loading_extents().as_ref() };
                match (segment, extents) {
                    (Some(segment), Some(extents)) if unsafe { xm1_loading_mode() } == 0 => self.plain_read(request, segment, extents),
                    (Some(segment), Some(_)) => self.plain_skip(request, segment),
                    _ => Self::failed(PrimaryError::Admission(AdmissionError::MissingSegment), Self::report_zero(), Retention::Released),
                }
            }
            CommandKind::Image5 => match unsafe { xm1_loading_segment(SEGMENT_IMAGE5).as_ref() } {
                Some(segment) => self.image5(request, segment),
                None => Self::failed(PrimaryError::Admission(AdmissionError::MissingSegment), Self::report_zero(), Retention::Released),
            },
            _ => self.delegated(request),
        }
    }
}

