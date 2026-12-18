use core::mem::offset_of;
use crate::nand::BLOCK_BYTES;
use crate::resident_transactions::{Boundary, Transaction};

const INVALID_SELECTION: i32 = -30;
const BLOCK_SHIFT: u32 = BLOCK_BYTES.trailing_zeros();
const AUXILIARY_ROWS: *const IndexedRead = 0x007c_8db0 as *const IndexedRead;
const REGION_ROWS: *const IndexedRead = 0x007c_8dd4 as *const IndexedRead;
const OVERLAY_ROWS: *const IndexedRead = 0x007c_8f9c as *const IndexedRead;
const REGION_FONTS: *const u32 = 0x007c_8ff0 as *const u32;
const FONT_ROWS: *const FontRead = 0x007c_907c as *const FontRead;
const ACTIVE_FONT: *mut u32 = 0x0082_857c as *mut u32;
const ACTIVE_AUXILIARY: *mut u32 = 0x0082_87f4 as *mut u32;

#[repr(transparent)]
#[derive(Clone, Copy)]
struct FlashOffset(u32);

#[repr(transparent)]
#[derive(Clone, Copy)]
struct TransferBlocks(u32);

#[repr(transparent)]
#[derive(Clone, Copy)]
struct Destination(u32);

#[repr(C)]
#[derive(Clone, Copy)]
struct IndexedRead {
    offset: FlashOffset,
    count: TransferBlocks,
    destination: Destination,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct FontRead {
    read: IndexedRead,
    enabled: u32,
}

struct Selection<const N: usize>(usize);

impl<const N: usize> Selection<N> {
    fn new(raw: u32) -> Option<Self> {
        let index = raw as usize;
        (index < N).then_some(Self(index))
    }
}

#[repr(C)]
struct SectionDescriptor {
    _kind: u32,
    destination: Destination,
    _resident: [u32; 3],
    offset: FlashOffset,
    flash_bytes: u32,
}

#[repr(u32)]
pub(super) enum ResourceSection { Two = 2, Three = 3 }

#[repr(u32)]
enum ReadSet { Indexed = 0, Alternate = 1 }

extern "C" {
    fn xm1_loading_lookup_resource(section: ResourceSection) -> *const SectionDescriptor;
    fn xm1_loading_read_indexed(block: u32, count: TransferBlocks, destination: Destination, set: ReadSet) -> i32;
    fn xm1_loading_read_resource(block: u32, count: TransferBlocks, destination: Destination,
        progress: Option<unsafe extern "C" fn(u32)>, set: ReadSet) -> i32;
}

impl IndexedRead {
    unsafe fn execute(self) -> i32 {
        unsafe { xm1_loading_read_indexed(self.offset.0 >> BLOCK_SHIFT, self.count, self.destination, ReadSet::Indexed) }
    }
}

pub(super) unsafe fn fixed_block(transaction: &mut Transaction<'_>) -> i32 {
    let block = 0xd9;
    let count = TransferBlocks(0);
    let destination = Destination(0x0290_c800);
    transaction.observe(Boundary::FixedBlock, [block, count.0, destination.0], || {
        unsafe { xm1_loading_read_indexed(block, count, destination, ReadSet::Alternate) as u32 }
    }) as i32
}

pub(super) unsafe fn section(section: ResourceSection) -> i32 {
    unsafe {
        let descriptor = xm1_loading_lookup_resource(section);
        if descriptor.is_null() {
            // Stock holds the loader at a missing resource descriptor.
            loop {}
        }
        let offset = descriptor.wrapping_byte_add(offset_of!(SectionDescriptor, offset)).cast::<FlashOffset>().read_volatile();
        let bytes = descriptor.wrapping_byte_add(offset_of!(SectionDescriptor, flash_bytes)).cast::<u32>().read_volatile();
        let destination = descriptor.wrapping_byte_add(offset_of!(SectionDescriptor, destination)).cast::<Destination>().read_volatile();
        let blocks = TransferBlocks(bytes.wrapping_add(BLOCK_BYTES - 1) >> BLOCK_SHIFT);
        xm1_loading_read_resource(offset.0 >> BLOCK_SHIFT, blocks, destination, None, ReadSet::Alternate)
    }
}

pub(super) unsafe fn auxiliary(raw: u32) -> i32 {
    let Some(selection) = Selection::<3>::new(raw) else { return INVALID_SELECTION };
    unsafe {
        if ACTIVE_AUXILIARY.read_volatile() == raw { return 0; }
        let status = AUXILIARY_ROWS.wrapping_add(selection.0).read_volatile().execute();
        if status == 0 { ACTIVE_AUXILIARY.write_volatile(raw); }
        status
    }
}

pub(super) unsafe fn overlay(raw: u32) -> i32 {
    let Some(selection) = Selection::<7>::new(raw) else { return INVALID_SELECTION };
    unsafe { OVERLAY_ROWS.wrapping_add(selection.0).read_volatile().execute() }
}

pub(super) unsafe fn region(raw: u32) -> i32 {
    let Some(selection) = Selection::<35>::new(raw) else { return INVALID_SELECTION };
    unsafe {
        let font = REGION_FONTS.wrapping_add(selection.0).read_volatile();
        if ACTIVE_FONT.read_volatile() != font {
            let Some(index) = Selection::<3>::new(font) else { return INVALID_SELECTION };
            let row = FONT_ROWS.wrapping_add(index.0);
            if row.wrapping_byte_add(offset_of!(FontRead, enabled)).cast::<u32>().read_volatile() != 0 {
                let status = row.cast::<IndexedRead>().read_volatile().execute();
                // The stock font cache records the attempted selection on failure too.
                ACTIVE_FONT.write_volatile(font);
                if status != 0 { return status; }
            }
        }
        REGION_ROWS.wrapping_add(selection.0).read_volatile().execute()
    }
}
