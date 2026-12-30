use core::ptr::read_volatile;
use core::sync::atomic::{AtomicU32, Ordering, fence};

use calibration_liveview::CalibrationRegion;
use crate::nand::dma_read::ByteCount;
use crate::protocol::RequestId;
use crate::calibration_slice::FlashOffset;
use crate::resident_selection::IndexedCommand;
#[cfg(loading_resident_calibration)]
use crate::{
    nand::dma_read::{AdmissionError, PrimaryError},
    resident_selection::StorageFailure,
    calibration_slice::Medium,
    resident_calibration::{CACHE_BASE, TEMPLATE_BYTES, TEMPLATE_START},
    Retention,
};

#[cfg(not(any(loading_resident_indexed, loading_resident_calibration)))]
const CAPACITY: usize = 11;
#[cfg(all(loading_resident_indexed, not(loading_resident_calibration)))]
const CAPACITY: usize = 16;
#[cfg(loading_resident_calibration)]
const CAPACITY: usize = 40;
const SCHEMA: u32 = if cfg!(loading_resident_calibration) { 3 } else if cfg!(loading_resident_indexed) { 2 } else { 1 };

#[cfg(loading_resident_indexed)]
#[no_mangle]
#[used]
#[link_section = ".rodata.resident_indexed_profile"]
static XM1_RESIDENT_INDEXED_PROFILE: u32 = SCHEMA;
#[cfg(loading_resident_calibration)]
#[no_mangle]
#[used]
#[link_section = ".rodata.resident_indexed_profile"]
static XM1_RESIDENT_CALIBRATION_PROFILE: u32 = SCHEMA;
const CONFIGURATION: *const *mut u8 = 0x0096_ca50 as *const *mut u8;

#[repr(u32)]
#[derive(Clone, Copy)]
pub(super) enum Boundary {
    FixedBlock = 1,
    AdjustmentDefault = 2,
    AdjustmentThird = 3,
    AdjustmentFirst = 4,
    AdjustmentFourth = 5,
    AdjustmentSecond = 6,
    AdjustmentFifth = 7,
    AdjustmentTemplate = 8,
    CurrentTask = 9,
    ReleasePost = 10,
    ReleaseSleep = 11,
    #[cfg(loading_resident_indexed)]
    IndexedSpare = 12,
    #[cfg(loading_resident_indexed)]
    IndexedTable = 13,
    #[cfg(loading_resident_calibration)]
    ScratchAcquire = 14,
    #[cfg(loading_resident_calibration)]
    ScratchRelease = 15,
    #[cfg(loading_resident_calibration)]
    ProfileBlocks = 16,
    #[cfg(loading_resident_calibration)]
    TemplateBlocks = 17,
}

#[repr(u32)]
enum Phase { Intent = 1, Returned = 2 }

#[repr(u32)]
enum TemplateDecision { Skipped = 1, Selected = 2 }

#[repr(C)]
struct Slot {
    publication: AtomicU32,
    request: AtomicU32,
    entered: AtomicU32,
    returned: AtomicU32,
    raw: AtomicU32,
    arguments: [AtomicU32; 3],
}

#[repr(C, align(32))]
struct Receipt {
    schema: AtomicU32,
    overflow: AtomicU32,
    template_decision: AtomicU32,
    template_request: AtomicU32,
    reserved: [u32; 4],
    slots: [Slot; CAPACITY],
}

const _: () = assert!(core::mem::size_of::<Slot>() == 32 && core::mem::size_of::<Receipt>() == 32 * (1 + CAPACITY));

extern "C" {
    static xm1_resident_boundary_receipt_uncached: Receipt;
}

fn tick() -> u32 { unsafe { read_volatile(0x400c_0800 as *const u32) } }

pub(super) struct Journal { next: usize, receipt: &'static Receipt }

impl Journal {
    pub(super) fn new() -> Self {
        let receipt = unsafe { &xm1_resident_boundary_receipt_uncached };
        receipt.schema.store(SCHEMA, Ordering::Release);
        Self { next: 0, receipt }
    }

    pub(super) fn transaction(&mut self, request: RequestId) -> Transaction<'_> {
        Transaction { journal: self, request }
    }
}

pub(super) struct Transaction<'a> { journal: &'a mut Journal, request: RequestId }

impl Transaction<'_> {
    #[inline(never)]
    fn allocate(&mut self, arguments: [u32; 3], entered: u32) -> Option<&Slot> {
        let Some(slot) = self.journal.receipt.slots.get(self.journal.next) else {
            self.journal.receipt.overflow.store(1, Ordering::Release);
            return None;
        };
        self.journal.next += 1;
        slot.request.store(self.request.word(), Ordering::Relaxed);
        for (word, value) in slot.arguments.iter().zip(arguments) { word.store(value, Ordering::Relaxed); }
        slot.entered.store(entered, Ordering::Relaxed);
        Some(slot)
    }

    fn handback(slot: &Slot, boundary: Boundary, raw: u32) {
        slot.raw.store(raw, Ordering::Relaxed);
        slot.returned.store(tick(), Ordering::Relaxed);
        slot.publication.store(((boundary as u32) << 8) | Phase::Returned as u32, Ordering::Release);
    }

    pub(super) fn observe(&mut self, boundary: Boundary, arguments: [u32; 3], call: impl FnOnce() -> u32) -> u32 {
        let slot = self.allocate(arguments, tick());
        if let Some(slot) = slot {
            slot.publication.store(((boundary as u32) << 8) | Phase::Intent as u32, Ordering::Release);
            fence(Ordering::SeqCst);
        }
        let raw = call();
        if let Some(slot) = slot { Self::handback(slot, boundary, raw); }
        raw
    }

    #[cfg(loading_resident_calibration)]
    fn summarize(&mut self, boundary: Boundary, arguments: [u32; 3], entered: u32, raw: i32) {
        if let Some(slot) = self.allocate(arguments, entered) { Self::handback(slot, boundary, raw as u32); }
    }

    fn template(&mut self, selected: bool) {
        let receipt = self.journal.receipt;
        if receipt.template_decision.load(Ordering::Relaxed) != 0 { return; }
        let decision = if selected { TemplateDecision::Selected } else { TemplateDecision::Skipped };
        receipt.template_request.store(self.request.word(), Ordering::Relaxed);
        receipt.template_decision.store(decision as u32, Ordering::Release);
    }
}

#[cfg(not(loading_resident_calibration))]
extern "C" {
    fn xm1_loading_read_adjustment(destination: *mut u8, offset: FlashOffset, size: u32) -> i32;
    fn xm1_loading_read_template(destination: *mut u8, offset: FlashOffset, size: u32) -> i32;
}

#[derive(Clone, Copy)]
struct DescriptorKey(u16);

impl DescriptorKey {
    unsafe fn read_bits(self) -> Option<u32> {
        unsafe {
            let byte = |delta: usize| configuration().map(|base| u32::from(base.wrapping_add(self.0 as usize + delta).read_volatile()));
            let high = byte(2)?;
            let middle = byte(1)?;
            let low = byte(0)?;
            Some(((high << 16) | (middle << 8) | low) * 34)
        }
    }
}

unsafe fn configuration() -> Option<*mut u8> {
    let base = unsafe { CONFIGURATION.read_volatile() };
    #[cfg(loading_resident_calibration)]
    if base as u32 != CACHE_BASE { return None; }
    Some(base)
}

fn refuse_configuration(_command: &mut IndexedCommand<'_>) -> i32 {
    #[cfg(loading_resident_calibration)]
    _command.remember(StorageFailure::new(PrimaryError::Admission(AdmissionError::Descriptor), Retention::Released));
    -30
}

const ADJUSTMENTS: [(CalibrationRegion, DescriptorKey, Boundary); 6] = [
    (CalibrationRegion::Default, DescriptorKey(0x28e0), Boundary::AdjustmentDefault),
    (CalibrationRegion::Third, DescriptorKey(0x28f2), Boundary::AdjustmentThird),
    (CalibrationRegion::First, DescriptorKey(0x28e6), Boundary::AdjustmentFirst),
    (CalibrationRegion::Fourth, DescriptorKey(0x28f8), Boundary::AdjustmentFourth),
    (CalibrationRegion::Second, DescriptorKey(0x28ec), Boundary::AdjustmentSecond),
    (CalibrationRegion::Fifth, DescriptorKey(0x28fe), Boundary::AdjustmentFifth),
];

pub(super) unsafe fn copy_adjustments(command: &mut IndexedCommand<'_>) -> i32 {
    unsafe {
        for (region, key, boundary) in ADJUSTMENTS {
            let Some(padded) = key.read_bits() else { return refuse_configuration(command); };
            let Some(tail) = DescriptorKey(key.0 + 3).read_bits() else { return refuse_configuration(command); };
            let bytes = ByteCount::new((padded.div_ceil(64) * 8 + tail.div_ceil(8)) as usize);
            let offset = FlashOffset(region.offset() as u32);
            let Some(base) = configuration() else { return refuse_configuration(command); };
            let destination = base.wrapping_add(region.offset());
            let arguments = [destination as u32, offset.0, bytes.get() as u32];
            #[cfg(not(loading_resident_calibration))]
            command.transaction.observe(boundary, arguments, || {
                xm1_loading_read_adjustment(destination, offset, bytes.get() as u32) as u32
            });
            #[cfg(loading_resident_calibration)]
            {
                let entered = tick();
                let raw = command.calibration_slice(Medium::Profile, offset, bytes);
                command.transaction.summarize(boundary, arguments, entered, raw);
                if command.failed() { return raw; }
            }
        }
        let Some(base) = configuration() else { return refuse_configuration(command); };
        let selected = base.wrapping_add(0x244).read_volatile() == 1;
        command.transaction.template(selected);
        if selected {
            #[cfg(not(loading_resident_calibration))]
            {
                let destination = base.wrapping_add(0x3000);
                command.transaction.observe(Boundary::AdjustmentTemplate, [destination as u32, 0x3000, 0x3f000], || {
                    xm1_loading_read_template(destination, FlashOffset(0x3000), 0x3f000) as u32
                });
            }
            #[cfg(loading_resident_calibration)]
            {
                let entered = tick();
                let raw = command.calibration_slice(Medium::Template, FlashOffset(TEMPLATE_START), ByteCount::new(TEMPLATE_BYTES as usize));
                command.transaction.summarize(Boundary::AdjustmentTemplate, [CACHE_BASE + TEMPLATE_START, TEMPLATE_START, TEMPLATE_BYTES], entered, raw);
                if command.failed() { return raw; }
            }
        }
    }
    // The stock command returns zero after every returning read, including errors.
    0
}
