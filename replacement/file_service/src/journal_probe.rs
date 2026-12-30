use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU32, Ordering};

use crate::stock::{address, read_word};

const CONTEXT_CELL: u32 = 0x910204;
const PLAY_CONTEXT: u32 = 0x42163800;
const DEVICE_OFFSET: u32 = 0x114;
const CAPACITY_OFFSET: u32 = 0x16c50;
const DEVICE_ZERO_KIND_CELL: u32 = 0x917f6c;
const REMOVABLE_SD: u32 = 6;
const SECTORS_PER_SLOT: u32 = 8;
const BYTES_PER_SLOT: usize = 4096;
const DRAM_ALIAS: u32 = 0x40000000;

struct Lba(u32);

enum Slot {
    First,
    Second,
}

#[repr(u32)]
enum Phase {
    Initial,
    FirstPending,
    FirstReturned,
    SecondPending,
    SecondReturned,
    Refused,
}

#[repr(C, align(4096))]
struct Pages(UnsafeCell<[[u8; BYTES_PER_SLOT]; 2]>);

// The page service has exclusive access to each buffer from submission through its callback.
unsafe impl Sync for Pages {}

#[repr(C)]
struct Receipt {
    phase: AtomicU32,
    context: AtomicU32,
    first_status: AtomicU32,
    second_status: AtomicU32,
}

#[link_section = ".bss.XM1_JOURNAL_PROBE_PAGES"]
#[no_mangle]
static XM1_JOURNAL_PROBE_PAGES: Pages = Pages(UnsafeCell::new([[0; BYTES_PER_SLOT]; 2]));

#[link_section = ".bss.XM1_JOURNAL_PROBE_RECEIPT"]
#[no_mangle]
static XM1_JOURNAL_PROBE_RECEIPT: Receipt = Receipt {
    phase: AtomicU32::new(Phase::Initial as u32),
    context: AtomicU32::new(0),
    first_status: AtomicU32::new(0),
    second_status: AtomicU32::new(0),
};

extern "C" {
    fn file_service_submit_read_pages(callback: extern "C" fn(u32), first: u32, count: u32, buffer: u32);
}

impl Slot {
    fn first_sector(&self) -> Lba {
        match self {
            Self::First => Lba(65776),
            Self::Second => Lba(65784),
        }
    }

    fn pending(&self) -> Phase {
        match self {
            Self::First => Phase::FirstPending,
            Self::Second => Phase::SecondPending,
        }
    }

    fn buffer(&self) -> u32 {
        address(XM1_JOURNAL_PROBE_PAGES.0.get()) + DRAM_ALIAS + match self {
            Self::First => 0,
            Self::Second => BYTES_PER_SLOT as u32,
        }
    }
}

fn context_allows(slot: &Slot) -> bool {
    read_word(CONTEXT_CELL) == PLAY_CONTEXT
        && read_word(PLAY_CONTEXT + DEVICE_OFFSET) == 0
        && read_word(DEVICE_ZERO_KIND_CELL) == REMOVABLE_SD
        && u64::from(slot.first_sector().0) + u64::from(SECTORS_PER_SLOT)
            <= u64::from(read_word(PLAY_CONTEXT + CAPACITY_OFFSET))
}

pub(crate) fn offer() {
    let receipt = &XM1_JOURNAL_PROBE_RECEIPT;
    let phase = receipt.phase.load(Ordering::Acquire);
    let (slot, callback): (_, extern "C" fn(u32)) = match phase {
        p if p == Phase::Initial as u32 => (Slot::First, first_returned),
        p if p == Phase::FirstReturned as u32 => (Slot::Second, second_returned),
        _ => return,
    };
    let allowed = context_allows(&slot);
    let next = if allowed { slot.pending() } else { Phase::Refused };
    if receipt.phase.compare_exchange(phase, next as u32, Ordering::AcqRel, Ordering::Acquire).is_err() || !allowed {
        return;
    }
    receipt.context.store(PLAY_CONTEXT, Ordering::Release);
    unsafe { file_service_submit_read_pages(callback, slot.first_sector().0, SECTORS_PER_SLOT, slot.buffer()) };
}

extern "C" fn first_returned(status: u32) { returned(Slot::First, status); }
extern "C" fn second_returned(status: u32) { returned(Slot::Second, status); }

fn returned(slot: Slot, status: u32) {
    let receipt = &XM1_JOURNAL_PROBE_RECEIPT;
    let (returned, status_word) = match slot {
        Slot::First => (Phase::FirstReturned, &receipt.first_status),
        Slot::Second => (Phase::SecondReturned, &receipt.second_status),
    };
    let phase = slot.pending() as u32;
    if receipt.phase.load(Ordering::Acquire) != phase {
        return;
    }
    status_word.store(status, Ordering::Relaxed);
    let next = if status == 0 && context_allows(&slot) { returned } else { Phase::Refused };
    let _ = receipt.phase.compare_exchange(phase, next as u32, Ordering::Release, Ordering::Relaxed);
}
