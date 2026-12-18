use core::ptr::read_volatile;
use core::sync::atomic::{AtomicU32, Ordering, fence};

use calibration_liveview::CalibrationRegion;
use crate::nand::dma_read::ByteCount;
use crate::protocol::RequestId;

#[cfg(not(loading_resident_indexed))]
const CAPACITY: usize = 11;
#[cfg(loading_resident_indexed)]
const CAPACITY: usize = 16;
const SCHEMA: u32 = if cfg!(loading_resident_indexed) { 2 } else { 1 };

#[cfg(loading_resident_indexed)]
#[no_mangle]
#[used]
#[link_section = ".rodata.resident_indexed_profile"]
static XM1_RESIDENT_INDEXED_PROFILE: u32 = SCHEMA;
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
    fn enter(&mut self, boundary: Boundary, arguments: [u32; 3]) -> Option<&Slot> {
        let Some(slot) = self.journal.receipt.slots.get(self.journal.next) else {
            self.journal.receipt.overflow.store(1, Ordering::Release);
            return None;
        };
        self.journal.next += 1;
        slot.request.store(self.request.word(), Ordering::Relaxed);
        for (word, value) in slot.arguments.iter().zip(arguments) { word.store(value, Ordering::Relaxed); }
        slot.entered.store(tick(), Ordering::Relaxed);
        slot.publication.store(((boundary as u32) << 8) | Phase::Intent as u32, Ordering::Release);
        fence(Ordering::SeqCst);
        Some(slot)
    }

    pub(super) fn observe(&mut self, boundary: Boundary, arguments: [u32; 3], call: impl FnOnce() -> u32) -> u32 {
        let slot = self.enter(boundary, arguments);
        let raw = call();
        if let Some(slot) = slot {
            slot.raw.store(raw, Ordering::Relaxed);
            slot.returned.store(tick(), Ordering::Relaxed);
            slot.publication.store(((boundary as u32) << 8) | Phase::Returned as u32, Ordering::Release);
        }
        raw
    }

    fn template(&mut self, selected: bool) {
        let receipt = self.journal.receipt;
        if receipt.template_decision.load(Ordering::Relaxed) != 0 { return; }
        let decision = if selected { TemplateDecision::Selected } else { TemplateDecision::Skipped };
        receipt.template_request.store(self.request.word(), Ordering::Relaxed);
        receipt.template_decision.store(decision as u32, Ordering::Release);
    }
}

#[repr(transparent)]
struct FlashOffset(u32);

extern "C" {
    fn xm1_loading_read_adjustment(destination: *mut u8, offset: FlashOffset, size: u32) -> i32;
    fn xm1_loading_read_template(destination: *mut u8, offset: FlashOffset, size: u32) -> i32;
}

#[derive(Clone, Copy)]
struct DescriptorKey(u16);

impl DescriptorKey {
    unsafe fn read_bits(self) -> u32 {
        unsafe {
            let byte = |delta: usize| u32::from(CONFIGURATION.read_volatile().wrapping_add(self.0 as usize + delta).read_volatile());
            let high = byte(2);
            let middle = byte(1);
            let low = byte(0);
            ((high << 16) | (middle << 8) | low) * 34
        }
    }
}

const ADJUSTMENTS: [(CalibrationRegion, DescriptorKey, Boundary); 6] = [
    (CalibrationRegion::Default, DescriptorKey(0x28e0), Boundary::AdjustmentDefault),
    (CalibrationRegion::Third, DescriptorKey(0x28f2), Boundary::AdjustmentThird),
    (CalibrationRegion::First, DescriptorKey(0x28e6), Boundary::AdjustmentFirst),
    (CalibrationRegion::Fourth, DescriptorKey(0x28f8), Boundary::AdjustmentFourth),
    (CalibrationRegion::Second, DescriptorKey(0x28ec), Boundary::AdjustmentSecond),
    (CalibrationRegion::Fifth, DescriptorKey(0x28fe), Boundary::AdjustmentFifth),
];

pub(super) unsafe fn copy_adjustments(transaction: &mut Transaction<'_>) -> i32 {
    unsafe {
        for (region, key, boundary) in ADJUSTMENTS {
            let padded = key.read_bits().div_ceil(64) * 8;
            let tail = DescriptorKey(key.0 + 3).read_bits().div_ceil(8);
            let bytes = ByteCount::new((padded + tail) as usize);
            let offset = FlashOffset(region.offset() as u32);
            let destination = CONFIGURATION.read_volatile().wrapping_add(region.offset());
            transaction.observe(boundary, [destination as u32, offset.0, bytes.get() as u32], || {
                xm1_loading_read_adjustment(destination, offset, bytes.get() as u32) as u32
            });
        }
        let base = CONFIGURATION.read_volatile();
        let selected = base.wrapping_add(0x244).read_volatile() == 1;
        transaction.template(selected);
        if selected {
            let destination = base.wrapping_add(0x3000);
            transaction.observe(Boundary::AdjustmentTemplate, [destination as u32, 0x3000, 0x3f000], || {
                xm1_loading_read_template(destination, FlashOffset(0x3000), 0x3f000) as u32
            });
        }
    }
    // The stock command returns zero after every returning read, including errors.
    0
}
