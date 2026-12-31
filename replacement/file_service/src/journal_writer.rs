use core::cell::UnsafeCell;
use core::sync::atomic::{fence, AtomicU32, Ordering::{Acquire, Relaxed, Release}};

#[cfg(not(file_service_journal_startup_probe))]
use crate::cold_receipt::{self, CompletedPlayback as Sample};
#[cfg(file_service_journal_startup_probe)]
use crate::cold_receipt;
use crate::completion::{self, ClientStatus, Media, ReadinessMode};
#[cfg(file_service_journal_startup_probe)]
use crate::completion::RawStatus;
use crate::handles::Tag;
#[cfg(file_service_journal_startup_probe)]
use crate::journal_area::{self, is_generation};
#[cfg(file_service_journal_startup_probe)]
use crate::journal_rows::copy_rows;
use crate::media_io::{Device, Sectors};
#[cfg(file_service_journal_startup_probe)]
use crate::stock::{write_byte, write_half};
use crate::stock::{address, read_byte, read_half, read_word, write_word, ATTACH_STATE};
#[cfg(file_service_journal_startup_probe)]
use xm1_trace_wire::journal::{
    self, site, CAPACITY, CLOCK_HZ, CLOCK_MODULUS, CLOCK_SOURCE, RECORDS_OFFSET, RETAINED_ROW_BYTES, RETAINED_ROWS,
    REQUEST_ROW_BYTES, REQUEST_ROWS, RING_HEADER_BYTES, STACK_FIELD_BYTES, STACK_OFFSET, STATE_OFFSET, SUMMARY_BYTES,
    SUMMARY_OFFSET, TRACE_BYTES, TRACE_OFFSET, WRAP_CAPACITY, WRAP_OFFSET,
};
#[cfg(file_service_journal_startup_probe)]
use xm1_trace_wire::{display_progress, journal::state, journal_area_progress, journal_rows, queue_progress, semaphore_progress};
#[cfg(file_service_journal_startup_probe)]
use xm1_trace_wire::{Kind, Record, RECORD_BYTES};

#[cfg(not(file_service_journal_startup_probe))]
const HEADER: &[u8; 16] = b"XM1JNL01PLAYJ001";
#[cfg(file_service_journal_startup_probe)]
const HEADER: &[u8; 16] = &journal::TAG;
#[cfg(file_service_journal_startup_probe)]
const SEED_HEADER: &[u8; 16] = b"XM1JNL01BOOTJ001";
#[cfg(not(file_service_journal_startup_probe))]
const SEED_HEADER: &[u8; 16] = HEADER;
const BYTES: usize = 4096;
const CRC_AT: usize = BYTES - 4;
const SECTORS: Sectors = Sectors(8);
#[cfg(file_service_journal_startup_probe)]
const PARTITION_BOOT: Lba = Lba(2048);
const DEVICE: Device = Device(0);
const CONTEXT: u32 = 0x42163800;
const DRAM_ALIAS: u32 = 0x40000000;
pub(crate) const PLAY_CLOSE_CALLBACK: u32 = 0x0121a988;
#[cfg(file_service_journal_startup_probe)]
const ATTACH_REQUEST: u16 = 0x2c00;
#[cfg(file_service_journal_startup_probe)]
const OPEN_REQUEST: u16 = 0x2c17;
#[cfg(file_service_journal_startup_probe)]
const CAPACITY_REQUEST: u16 = 0x2c26;

#[derive(Clone, Copy)]
pub(crate) struct Lba(u32);

#[cfg(file_service_journal_startup_probe)]
#[no_mangle]
#[used]
#[link_section = ".rodata.XM1_JOURNAL_CARD_LAYOUT"]
static XM1_JOURNAL_CARD_LAYOUT: [u32; 4] = [u32::from_le_bytes(*b"SJP1"), 0, 0, 0];

/// The row copier's windows, which the stager reads to admit table rows.
#[cfg(file_service_journal_startup_probe)]
#[no_mangle]
#[used]
static XM1_JOURNAL_WINDOWS: [[u32; 2]; journal_rows::WINDOWS.len()] = journal_rows::WINDOWS;

// The row table's bounds and the slot bytes rows fill, for the stager.
#[cfg(file_service_journal_startup_probe)]
core::arch::global_asm!(
    ".globl XM1_JOURNAL_TABLE",
    ".set XM1_JOURNAL_TABLE, {table}",
    ".globl XM1_JOURNAL_FIRST_ROW",
    ".set XM1_JOURNAL_FIRST_ROW, {first}",
    ".globl XM1_JOURNAL_TABLE_END",
    ".set XM1_JOURNAL_TABLE_END, {end}",
    ".globl XM1_JOURNAL_ROWS",
    ".set XM1_JOURNAL_ROWS, {rows}",
    ".globl XM1_JOURNAL_ROWS_END",
    ".set XM1_JOURNAL_ROWS_END, {rows_end}",
    table = const journal_rows::TABLE,
    first = const journal_rows::FIRST_ROW,
    end = const journal_rows::TABLE_END,
    rows = const journal_rows::ROWS,
    rows_end = const journal_rows::ROWS_END,
);

/// Control builds: `JCK1` omits the second attach's transaction, `JVR1` makes its verification expect another build.
#[cfg(any(file_service_journal_startup_checkpoint, file_service_journal_startup_verify_refusal))]
#[no_mangle]
#[used]
#[link_section = ".rodata.XM1_JOURNAL_STARTUP_CONTROL"]
static XM1_JOURNAL_STARTUP_CONTROL: [u8; 4] =
    if cfg!(file_service_journal_startup_checkpoint) { *b"JCK1" } else { *b"JVR1" };

#[cfg(file_service_journal_startup_probe)]
struct PreparedLayout { first: Lba, boot_crc: u32 }

#[cfg(file_service_journal_startup_probe)]
impl PreparedLayout {
    fn load(mounted: Sectors) -> Option<Self> {
        let base = address(core::ptr::addr_of!(XM1_JOURNAL_CARD_LAYOUT)) + DRAM_ALIAS;
        let first = Lba(read_word(base + 4));
        let total = Sectors(read_word(base + 8));
        let boot_crc = read_word(base + 12);
        (read_word(base) == u32::from_le_bytes(*b"SJP1") && first.0 > PARTITION_BOOT.0 && first.0 % SECTORS.0 == 0
            && u64::from(first.0) + 2 * u64::from(SECTORS.0) <= u64::from(total.0) && total <= mounted)
            .then_some(Self { first, boot_crc })
    }
}

#[cfg(file_service_journal_startup_probe)]
#[derive(Clone, Copy)]
enum Phase {
    Idle,
    ReadingSeed,
    ReadingNext,
    Writing,
    Returned,
    VerifyingCapacity,
    WritingCapacity,
    Capacity,
    VerifyingOpen,
    WritingOpen,
    Open,
    VerifyingLastClose,
    WritingLastClose,
    Last,
    Refused,
}

#[cfg(file_service_journal_startup_probe)]
const _: () = assert!(
    Phase::Returned as u32 == xm1_trace_wire::journal::STARTUP_WRITTEN_PHASES.0
        && Phase::Last as u32 == xm1_trace_wire::journal::STARTUP_WRITTEN_PHASES.1
);

#[cfg(not(file_service_journal_startup_probe))]
#[repr(u32)]
enum Phase { Idle, ReadingSeed, ReadingNext, Writing, Returned, VerifyingB, WritingFinal, Final, Refused }

// The uncached page's four-byte offset selects the retained PIO path.
#[repr(C)]
struct Page {
    prefix: u32,
    bytes: UnsafeCell<[u8; BYTES]>,
}

// Only Task28 borrows the page, until the synchronous volume call returns.
unsafe impl Sync for Page {}

// The receipt must not share a cache line with the uncached PIO page.
#[repr(C, align(32))]
#[cfg(not(file_service_journal_startup_probe))]
struct Receipt {
    offered_tag: AtomicU32,
    phase: AtomicU32,
    read_seed: AtomicU32,
    read_next: AtomicU32,
    write_next: AtomicU32,
}

#[repr(C, align(32))]
#[cfg(file_service_journal_startup_probe)]
struct Receipt {
    offered_tag: AtomicU32,
    phase: AtomicU32,
    attach_returns: AtomicU32,
    read_seed: AtomicU32,
    read_next: AtomicU32,
    write_next: AtomicU32,
    read_final: AtomicU32,
    write_final: AtomicU32,
    read_capacity: AtomicU32,
    write_capacity: AtomicU32,
    read_open: AtomicU32,
    write_open: AtomicU32,
    read_last_close: AtomicU32,
    write_last_close: AtomicU32,
    /// Per core, the tick of the last `state::IRQ_PAINTED` paint (0 before the first).
    irq_paint_tick: [AtomicU32; 2],
}

#[no_mangle]
#[link_section = ".bss.XM1_JOURNAL_WRITER_PAGE"]
static XM1_JOURNAL_WRITER_PAGE: Page = Page { prefix: 0, bytes: UnsafeCell::new([0; BYTES]) };

#[cfg_attr(not(file_service_journal_startup_probe), no_mangle)]
#[cfg_attr(file_service_journal_startup_probe, export_name = "XM1_JOURNAL_STARTUP_RECEIPT")]
#[link_section = ".bss.XM1_JOURNAL_WRITER_RECEIPT"]
#[cfg(not(file_service_journal_startup_probe))]
static XM1_JOURNAL_WRITER_RECEIPT: Receipt = Receipt {
    offered_tag: AtomicU32::new(0), phase: AtomicU32::new(0), read_seed: AtomicU32::new(0),
    read_next: AtomicU32::new(0), write_next: AtomicU32::new(0),
};

#[cfg_attr(not(file_service_journal_startup_probe), no_mangle)]
#[cfg_attr(file_service_journal_startup_probe, export_name = "XM1_JOURNAL_STARTUP_RECEIPT")]
#[link_section = ".bss.XM1_JOURNAL_WRITER_RECEIPT"]
#[cfg(file_service_journal_startup_probe)]
static XM1_JOURNAL_WRITER_RECEIPT: Receipt = Receipt {
    offered_tag: AtomicU32::new(0), phase: AtomicU32::new(0), attach_returns: AtomicU32::new(0),
    read_seed: AtomicU32::new(0), read_next: AtomicU32::new(0), write_next: AtomicU32::new(0), read_final: AtomicU32::new(0),
    write_final: AtomicU32::new(0), read_capacity: AtomicU32::new(0), write_capacity: AtomicU32::new(0),
    read_open: AtomicU32::new(0), write_open: AtomicU32::new(0), read_last_close: AtomicU32::new(0),
    write_last_close: AtomicU32::new(0), irq_paint_tick: [AtomicU32::new(0), AtomicU32::new(0)],
};

#[cfg(file_service_journal_startup_probe)]
const KEEP_BYTES: usize = (CAPACITY * RECORD_BYTES) as usize;
#[cfg(file_service_journal_startup_probe)]
const WRAP_BYTES: usize = (WRAP_CAPACITY * RECORD_BYTES) as usize;

#[cfg(file_service_journal_startup_probe)]
#[repr(C)]
struct RequestRow { code: AtomicU32, entered: AtomicU32, returned: AtomicU32, residue: AtomicU32 }

#[cfg(file_service_journal_startup_probe)]
#[repr(C)]
struct RetainedRow { target: AtomicU32, calls: AtomicU32, nonzero: AtomicU32 }

#[cfg(file_service_journal_startup_probe)]
const fn request_rows() -> [RequestRow; REQUEST_ROWS as usize] {
    [const { RequestRow { code: AtomicU32::new(0), entered: AtomicU32::new(0), returned: AtomicU32::new(0), residue: AtomicU32::new(0) } };
        REQUEST_ROWS as usize]
}

#[cfg(file_service_journal_startup_probe)]
const fn retained_rows() -> [RetainedRow; RETAINED_ROWS as usize] {
    [const { RetainedRow { target: AtomicU32::new(0), calls: AtomicU32::new(0), nonzero: AtomicU32::new(0) } };
        RETAINED_ROWS as usize]
}

#[cfg(file_service_journal_startup_probe)]
#[repr(C)]
struct Ring {
    written: AtomicU32,
    stored: AtomicU32,
    foreign: AtomicU32,
    wrap_written: AtomicU32,
    request_overflow: AtomicU32,
    retained_overflow: AtomicU32,
    /// Transaction 1's registration and capacity, stored when it returns.
    first_volume: [AtomicU32; 2],
    bytes: UnsafeCell<[u8; KEEP_BYTES]>,
    wrap: UnsafeCell<[u8; WRAP_BYTES]>,
    requests: [RequestRow; REQUEST_ROWS as usize],
    retained: [RetainedRow; RETAINED_ROWS as usize],
}

#[cfg(file_service_journal_startup_probe)]
unsafe impl Sync for Ring {}

#[cfg(file_service_journal_startup_probe)]
#[link_section = ".bss.XM1_JOURNAL_RING"]
static XM1_JOURNAL_RING: Ring = Ring {
    written: AtomicU32::new(0), stored: AtomicU32::new(0), foreign: AtomicU32::new(0), wrap_written: AtomicU32::new(0),
    request_overflow: AtomicU32::new(0), retained_overflow: AtomicU32::new(0),
    first_volume: [AtomicU32::new(0), AtomicU32::new(0)],
    bytes: UnsafeCell::new([0; KEEP_BYTES]), wrap: UnsafeCell::new([0; WRAP_BYTES]),
    requests: request_rows(), retained: retained_rows(),
};

/// The lane an owned worker obtains at entry and passes to the stock boundary modules.
#[cfg(file_service_journal_startup_probe)]
#[derive(Clone, Copy)]
pub(crate) struct Lane {
    code: u16,
    source: u8,
    valid: bool,
}

#[cfg(file_service_journal_startup_probe)]
impl Lane {
    pub(crate) fn enter(header: u32) -> Lane {
        let code = read_half(header);
        let source = read_byte(header + 2);
        let valid = unsafe { file_service_current_task() } == u32::from(crate::routing::MEDIA_TASK);
        let lane = Lane { code, source, valid };
        if valid {
            lane.push(site::WORKER, Kind::OwnedEnter, packed(code, source), header);
            lane.summary_request(code, true, 0);
        } else {
            XM1_JOURNAL_RING.foreign.fetch_add(1, Relaxed);
            shared(site::WORKER, Kind::OwnedEnter, source, packed(code, source), header);
        }
        lane
    }

    pub(crate) fn code(&self) -> u16 { self.code }

    pub(crate) fn owned_return(&self, residue: u32) {
        if self.valid {
            self.push(site::WORKER, Kind::OwnedReturn, packed(self.code, self.source), residue);
            self.summary_request(self.code, false, residue);
        } else {
            shared(site::WORKER, Kind::OwnedReturn, self.source, packed(self.code, self.source), residue);
        }
    }

    pub(crate) fn retained_enter(&self, site: u16, target: u32) {
        if !self.valid { return; }
        self.push(site, Kind::RetainedEnter, target, 0);
        self.summary_retained(target, true, 0);
    }

    pub(crate) fn retained_return(&self, site: u16, target: u32, result: u32) {
        if !self.valid { return; }
        self.push(site, Kind::RetainedReturn, target, result);
        self.summary_retained(target, false, result);
    }

    fn push(&self, site: u16, kind: Kind, a: u32, b: u32) {
        if !self.valid { return; }
        let record = Record { clock: clock(), site, kind: kind as u8, context: 0, words: [a, b] };
        let index = XM1_JOURNAL_RING.written.fetch_add(1, Relaxed);
        if index < CAPACITY {
            let bytes = unsafe { &mut *XM1_JOURNAL_RING.bytes.get() };
            let at = index as usize * RECORD_BYTES as usize;
            bytes[at..at + 4].copy_from_slice(&record.clock.to_le_bytes());
            bytes[at + 4..at + 6].copy_from_slice(&record.site.to_le_bytes());
            bytes[at + 6] = record.kind;
            bytes[at + 7] = record.context;
            bytes[at + 8..at + 12].copy_from_slice(&record.words[0].to_le_bytes());
            bytes[at + 12..at + 16].copy_from_slice(&record.words[1].to_le_bytes());
            XM1_JOURNAL_RING.stored.store(index + 1, Relaxed);
        } else {
            let position = index - CAPACITY;
            let bytes = unsafe { &mut *XM1_JOURNAL_RING.wrap.get() };
            let at = (position % WRAP_CAPACITY) as usize * RECORD_BYTES as usize;
            bytes[at..at + 4].copy_from_slice(&record.clock.to_le_bytes());
            bytes[at + 4..at + 6].copy_from_slice(&record.site.to_le_bytes());
            bytes[at + 6] = record.kind;
            bytes[at + 7] = record.context;
            bytes[at + 8..at + 12].copy_from_slice(&record.words[0].to_le_bytes());
            bytes[at + 12..at + 16].copy_from_slice(&record.words[1].to_le_bytes());
            XM1_JOURNAL_RING.wrap_written.store(position + 1, Relaxed);
        }
    }

    fn summary_request(&self, code: u16, entered: bool, residue: u32) {
        if !self.valid { return; }
        let rows = &XM1_JOURNAL_RING.requests;
        let code = u32::from(code);
        let row = rows.iter().find(|row| row.code.load(Relaxed) == code)
            .or_else(|| rows.iter().find(|row| row.code.load(Relaxed) == 0));
        let Some(row) = row else { XM1_JOURNAL_RING.request_overflow.fetch_add(1, Relaxed); return; };
        row.code.store(code, Relaxed);
        if entered { row.entered.fetch_add(1, Relaxed); }
        else { row.returned.fetch_add(1, Relaxed); row.residue.store(residue, Relaxed); }
    }

    fn summary_retained(&self, target: u32, call: bool, result: u32) {
        if !self.valid { return; }
        let rows = &XM1_JOURNAL_RING.retained;
        let row = rows.iter().find(|row| row.target.load(Relaxed) == target)
            .or_else(|| rows.iter().find(|row| row.target.load(Relaxed) == 0));
        let Some(row) = row else { XM1_JOURNAL_RING.retained_overflow.fetch_add(1, Relaxed); return; };
        row.target.store(target, Relaxed);
        if call { row.calls.fetch_add(1, Relaxed); }
        else if result != 0 { row.nonzero.fetch_add(1, Relaxed); }
    }
}

#[cfg(file_service_journal_startup_probe)]
fn packed(code: u16, source: u8) -> u32 { (u32::from(source) << 16) | u32::from(code) }

/// Tick cell `0x400c0800` times the 30000-count reload plus the up-counting kernel timer.
#[cfg(file_service_journal_startup_probe)]
fn clock() -> u32 {
    const TICK: u32 = 0x400c0800;
    const COUNT: u32 = 0xfff91000;
    const RELOAD: u32 = 30_000;
    let mut tick = read_word(TICK);
    for _ in 0..4 {
        let count = read_word(COUNT);
        let again = read_word(TICK);
        if again == tick { return tick.wrapping_mul(RELOAD).wrapping_add(count); }
        tick = again;
    }
    tick.wrapping_mul(RELOAD)
}

// ---- The playback composition's shared recorder ----

/// Addresses fixed by the playback link.
#[cfg(file_service_journal_startup_probe)]
const TRACE_BASE: u32 = 0xad9000;
#[cfg(file_service_journal_startup_probe)]
const JPEG_PENDING: u32 = 0xadff00;
#[cfg(file_service_journal_startup_probe)]
const TRACE_MAGIC: u32 = u32::from_le_bytes(*b"XMTR");
#[cfg(file_service_journal_startup_probe)]
const TRACE_STATUS_OFFSET: u32 = 0x80;
#[cfg(file_service_journal_startup_probe)]
const TRACE_STATUS_STRIDE: u32 = 0x40;
#[cfg(file_service_journal_startup_probe)]
const TRACE_CORE_OFFSET: u32 = 0x140;
#[cfg(file_service_journal_startup_probe)]
const TRACE_CORE_STRIDE: u32 = 0x3000;
#[cfg(file_service_journal_startup_probe)]
const TRACE_KEEP_FIRST: u32 = 384;
#[cfg(file_service_journal_startup_probe)]
const TRACE_WRAPPING: u32 = 256;
#[cfg(file_service_journal_startup_probe)]
const TRACE_SLOT_BYTES: u32 = 16;
#[cfg(file_service_journal_startup_probe)]
const TRACE_EXCEPTION_OFFSET: u32 = 0x6830;
#[cfg(file_service_journal_startup_probe)]
const TRACE_EXCEPTION_STRIDE: u32 = 0x40;

/// Status-word offsets inside a core's `Status` block.
#[cfg(file_service_journal_startup_probe)]
const STATUS_KEEP_COMMITTED: u32 = 4;
#[cfg(file_service_journal_startup_probe)]
const STATUS_KEEP_DROPPED: u32 = 8;
#[cfg(file_service_journal_startup_probe)]
const STATUS_WRAP_WRITTEN: u32 = 12;
#[cfg(file_service_journal_startup_probe)]
const STATUS_WRAP_ACTIVE: u32 = 16;
#[cfg(file_service_journal_startup_probe)]
const STATUS_PANICS: u32 = 24;

/// As `xm1_trace::current_core`.
#[cfg(file_service_journal_startup_probe)]
fn current_core() -> u32 {
    let value: u32;
    // SAFETY: a CP14 debug identity read without side effects.
    unsafe { core::arch::asm!("mrc p14, 0, {0}, c2, c0, 0", out(reg) value, options(nomem, nostack, preserves_flags)) };
    u32::from(value != 0x4003)
}

#[cfg(file_service_journal_startup_probe)]
fn masked(f: impl FnOnce()) {
    let saved: u32;
    // SAFETY: saving CPSR and masking interrupts; not `nomem`, so it orders the compiler's accesses.
    unsafe { core::arch::asm!("mrs {0}, cpsr", "cpsid if", out(reg) saved, options(nostack, preserves_flags)) };
    f();
    // SAFETY: restores the mode and mask bits saved above, in the same mode.
    unsafe { core::arch::asm!("msr cpsr_c, {0}", in(reg) saved, options(nostack)) };
}

/// A client-task event, sent only once the recorder's header exists.
#[cfg(file_service_journal_startup_probe)]
fn shared(site: u16, kind: Kind, context: u8, a: u32, b: u32) {
    let base = TRACE_BASE | DRAM_ALIAS;
    if read_word(base) != TRACE_MAGIC { return; }
    let clock = clock();
    masked(|| write_shared(base, current_core(), site, kind as u8, context, clock, a, b));
}

/// `xm1_trace`'s `Trace::write` placement rule.
#[cfg(file_service_journal_startup_probe)]
fn write_shared(base: u32, core: u32, site: u16, kind: u8, context: u8, clock: u32, a: u32, b: u32) {
    let status = base + TRACE_STATUS_OFFSET + core * TRACE_STATUS_STRIDE;
    let rings = base + TRACE_CORE_OFFSET + core * TRACE_CORE_STRIDE;
    let claimed = read_word(status);
    if claimed < TRACE_KEEP_FIRST {
        write_word(status, claimed + 1);
        let slot = rings + claimed * TRACE_SLOT_BYTES;
        write_slot(slot, clock, site, context, a, b);
        write_byte(slot + 6, kind & 0x7f);
        write_word(status + STATUS_KEEP_COMMITTED, claimed + 1);
    } else {
        let dropped = read_word(status + STATUS_KEEP_DROPPED);
        write_word(status + STATUS_KEEP_DROPPED, dropped.saturating_add(1));
        write_word(status + STATUS_WRAP_ACTIVE, 1);
        let index = read_word(status + STATUS_WRAP_WRITTEN);
        let slot = rings + (TRACE_KEEP_FIRST + index % TRACE_WRAPPING) * TRACE_SLOT_BYTES;
        write_byte(slot + 6, 0);
        write_slot(slot, clock, site, context, a, b);
        write_byte(slot + 6, (kind & 0x7f) | (((index / TRACE_WRAPPING) & 1) as u8) << 7);
        write_word(status + STATUS_WRAP_WRITTEN, index.wrapping_add(1));
        write_word(status + STATUS_WRAP_ACTIVE, 0);
    }
}

#[cfg(file_service_journal_startup_probe)]
fn write_slot(slot: u32, clock: u32, site: u16, context: u8, a: u32, b: u32) {
    write_word(slot, clock);
    write_half(slot + 4, site);
    write_byte(slot + 7, context);
    write_word(slot + 8, a);
    write_word(slot + 12, b);
}

extern "C" {
    fn file_service_current_task() -> u32;
    fn file_service_read_pages(device: u32, first: u32, count: u32, buffer: u32) -> u32;
    fn file_service_write_pages(device: u32, first: u32, count: u32, buffer: u32) -> u32;
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Volume {
    registration: u32,
    capacity: Sectors,
}

fn volume() -> Option<Volume> {
    if read_word(0x910204) != CONTEXT || read_word(CONTEXT + 0x114) != DEVICE.0
        || read_word(0x917f6c) != 6 || read_word(0x95c9a4) != DEVICE.0
        || read_word(0x9738c8) != 6 {
        return None;
    }
    let registration = read_word(0x95c998);
    let capacity = Sectors(read_word(CONTEXT + 0x16c50));
    let flags = read_byte(CONTEXT + 0x16bd8);
    (registration != 0 && completion::readiness(Media::Present { flags }, ReadinessMode(1)).status == ClientStatus::OK)
        .then_some(Volume { registration, capacity })
}

pub(crate) fn offer(tag: u32) {
    if tag == 0 || !cold_receipt::second_playback_close(tag) { return; }
    XM1_JOURNAL_WRITER_RECEIPT.offered_tag.store(tag, Release);
}

pub(crate) struct Completion { sample: Sample, volume: Volume, #[cfg(file_service_journal_startup_probe)] generation: u32 }

#[cfg(not(file_service_journal_startup_probe))]
pub(crate) fn closing(tag: Tag, status: u32) -> Option<Completion> {
    let receipt = &XM1_JOURNAL_WRITER_RECEIPT;
    if status != 0 || receipt.offered_tag.load(Acquire) != tag.word()
        || unsafe { file_service_current_task() } != u32::from(crate::routing::MEDIA_TASK) {
        return None;
    }
    Some(Completion { sample: cold_receipt::completed_playback(tag)?, volume: volume()? })
}

#[cfg(file_service_journal_startup_probe)]
pub(crate) fn closing(tag: Tag, status: u32) -> Option<Completion> {
    let receipt = &XM1_JOURNAL_WRITER_RECEIPT;
    if status != 0 || receipt.offered_tag.load(Acquire) != tag.word()
        || unsafe { file_service_current_task() } != u32::from(crate::routing::MEDIA_TASK) {
        return None;
    }
    cold_receipt::completed_playback(tag)?;
    Some(Completion { sample: sample(read_word(BUILD_WORD)), volume: volume()?, generation: 5 })
}

#[cfg(file_service_journal_startup_probe)]
const ROOT_RECEIPT: u32 = 0x40aca760;
#[cfg(file_service_journal_startup_probe)]
const APP_RECEIPT: u32 = 0x40aca9c0;
#[cfg(file_service_journal_startup_probe)]
const BUILD_WORD: u32 = 0x40aca410;
#[cfg(file_service_journal_startup_probe)]
const TICK: u32 = 0x400c0800;

#[cfg(file_service_journal_startup_probe)]
struct Sample {
    build: u32,
    tick: u32,
    root: [u32; 16],
    startup: [u32; 16],
}

/// No receipt word gates a write.
#[cfg(file_service_journal_startup_probe)]
fn sample(build: u32) -> Sample {
    Sample {
        build,
        tick: read_word(TICK),
        root: core::array::from_fn(|i| read_word(ROOT_RECEIPT + 4 * i as u32)),
        startup: core::array::from_fn(|i| read_word(APP_RECEIPT + 4 * i as u32)),
    }
}

#[cfg(file_service_journal_startup_probe)]
fn checkpoint() -> Option<Completion> {
    if unsafe { file_service_current_task() } != u32::from(crate::routing::MEDIA_TASK) {
        return None;
    }
    let volume = volume()?;
    Some(Completion { sample: sample(read_word(BUILD_WORD)), volume, generation: 0 })
}

#[cfg(not(file_service_journal_startup_probe))]
pub(crate) fn playback_close(completion: Completion) {
    let receipt = &XM1_JOURNAL_WRITER_RECEIPT;
    if receipt.phase.compare_exchange(Phase::Idle as u32, Phase::ReadingSeed as u32, Relaxed, Relaxed).is_err() {
        return;
    }
    let passed = transact(completion, receipt);
    receipt.phase.store(if passed { Phase::Returned } else { Phase::Refused } as u32, Release);
}

#[cfg(file_service_journal_startup_probe)]
pub(crate) fn playback_close(completion: Completion) {
    if cfg!(file_service_journal_startup_first_only) { return; }
    let receipt = &XM1_JOURNAL_WRITER_RECEIPT;
    let generation = completion.generation;
    let (previous, verifying, writing, done) = match generation {
        5 => (Phase::Open, Phase::VerifyingLastClose, Phase::WritingLastClose, Phase::Last),
        _ => return,
    };
    if receipt.phase.compare_exchange(previous as u32, verifying as u32, Release, Relaxed).is_err() { return; }
    if transact(receipt, completion, None, &step(generation)) {
        let _ = receipt.phase.compare_exchange(writing as u32, done as u32, Release, Relaxed);
    } else {
        refuse(&receipt.phase, verifying, writing);
    }
}

#[cfg(file_service_journal_startup_probe)]
pub(crate) fn after_worker_return(lane: &Lane) {
    if !lane.valid { return; }
    let receipt = &XM1_JOURNAL_WRITER_RECEIPT;
    match lane.code() {
        ATTACH_REQUEST => {
            let ordinal = receipt.attach_returns.fetch_add(1, Relaxed);
            #[cfg(file_service_journal_startup_checkpoint)]
            return;
            if receipt.phase.compare_exchange(Phase::Idle as u32, Phase::ReadingSeed as u32, Release, Relaxed).is_err() {
                return;
            }
            progress_put(display_progress::ATTACH_ORDINAL, ordinal + 1);
            match transact_first(receipt, lane, ordinal) {
                Attach::Written { passed: true } => {
                    let _ = receipt.phase.compare_exchange(Phase::Writing as u32, Phase::Returned as u32, Release, Relaxed);
                }
                Attach::Written { passed: false } => refuse(&receipt.phase, Phase::ReadingSeed, Phase::Writing),
                Attach::Unwritten => {
                    let phase = &receipt.phase;
                    let released = phase.compare_exchange(Phase::ReadingSeed as u32, Phase::Idle as u32, Release, Relaxed)
                        .or_else(|_| phase.compare_exchange(Phase::ReadingNext as u32, Phase::Idle as u32, Release, Relaxed));
                    if released.is_ok() { progress_put(display_progress::ATTACH_RELEASED, ordinal + 1); }
                }
            }
        }
        CAPACITY_REQUEST => advance(receipt, lane, 3, Phase::Returned, Phase::VerifyingCapacity, Phase::WritingCapacity, Phase::Capacity),
        OPEN_REQUEST => advance(receipt, lane, 4, Phase::Capacity, Phase::VerifyingOpen, Phase::WritingOpen, Phase::Open),
        _ => {}
    }
}

#[cfg(file_service_journal_startup_probe)]
fn advance(receipt: &'static Receipt, lane: &Lane, generation: u32, previous: Phase, verifying: Phase, writing: Phase, done: Phase) {
    if cfg!(file_service_journal_startup_first_only) { return; }
    if receipt.phase.compare_exchange(previous as u32, verifying as u32, Release, Relaxed).is_err() { return; }
    let Some(completion) = checkpoint() else { refuse(&receipt.phase, verifying, writing); return; };
    if transact(receipt, completion, Some(lane), &step(generation)) {
        let _ = receipt.phase.compare_exchange(writing as u32, done as u32, Release, Relaxed);
    } else {
        refuse(&receipt.phase, verifying, writing);
    }
}

#[cfg(file_service_journal_startup_probe)]
fn refuse(phase: &AtomicU32, verifying: Phase, writing: Phase) {
    let _ = phase.compare_exchange(verifying as u32, Phase::Refused as u32, Release, Relaxed)
        .or_else(|_| phase.compare_exchange(writing as u32, Phase::Refused as u32, Release, Relaxed));
}

#[cfg(file_service_journal_startup_probe)]
#[derive(Clone, Copy)]
enum Slot { First, Next }

#[cfg(file_service_journal_startup_probe)]
struct Step {
    verifying: Phase,
    writing: Phase,
    generation: u32,
    previous: u32,
    read: Slot,
    write: Slot,
    site: u16,
    read_status: &'static AtomicU32,
    write_status: &'static AtomicU32,
    prior_status: &'static AtomicU32,
}

#[cfg(file_service_journal_startup_probe)]
fn step(generation: u32) -> Step {
    let receipt = &XM1_JOURNAL_WRITER_RECEIPT;
    match generation {
        3 => Step { verifying: Phase::VerifyingCapacity, writing: Phase::WritingCapacity, generation: 3, previous: 2,
            read: Slot::Next, write: Slot::First, site: site::JOURNAL_FINAL,
            read_status: &receipt.read_capacity, write_status: &receipt.write_capacity, prior_status: &receipt.write_next },
        4 => Step { verifying: Phase::VerifyingOpen, writing: Phase::WritingOpen, generation: 4, previous: 3,
            read: Slot::First, write: Slot::Next, site: site::JOURNAL_PLAY,
            read_status: &receipt.read_open, write_status: &receipt.write_open, prior_status: &receipt.write_capacity },
        5 => Step { verifying: Phase::VerifyingLastClose, writing: Phase::WritingLastClose, generation: 5, previous: 4,
            read: Slot::Next, write: Slot::First, site: site::JOURNAL_PLAY,
            read_status: &receipt.read_last_close, write_status: &receipt.write_last_close, prior_status: &receipt.write_open },
        _ => Step { verifying: Phase::Refused, writing: Phase::Refused, generation, previous: 0,
            read: Slot::First, write: Slot::First, site: site::JOURNAL,
            read_status: &receipt.read_seed, write_status: &receipt.write_next, prior_status: &receipt.read_seed },
    }
}

#[cfg(file_service_journal_startup_probe)]
struct Card { first: Lba, next: Lba, page: u32 }

#[cfg(file_service_journal_startup_probe)]
impl Card {
    fn lba(&self, slot: Slot) -> Lba { match slot { Slot::First => self.first, Slot::Next => self.next } }
}

#[cfg(file_service_journal_startup_probe)]
fn same_card(expected: Volume) -> bool {
    let first_volume = &XM1_JOURNAL_RING.first_volume;
    expected.registration == first_volume[0].load(Relaxed) && expected.capacity.0 == first_volume[1].load(Relaxed)
}

#[cfg(file_service_journal_startup_probe)]
fn card(expected: Volume, lane: Option<&Lane>) -> Option<Card> {
    let layout = PreparedLayout::load(expected.capacity)?;
    let page = address(XM1_JOURNAL_WRITER_PAGE.bytes.get()) + DRAM_ALIAS;
    let first = layout.first;
    let next = Lba(first.0 + SECTORS.0);
    let read_ok = read_pages(page, PARTITION_BOOT, Sectors(1), None, expected, lane);
    (read_ok && crc32(&unsafe { &*(page as *const [u8; BYTES]) }[..512]) == layout.boot_crc)
        .then_some(Card { first, next, page })
}

/// How an attach transaction ended: `Unwritten` when it refused before its write began, which returns the writer to
/// Idle so the next attach retries.
#[cfg(file_service_journal_startup_probe)]
enum Attach { Written { passed: bool }, Unwritten }

#[cfg(file_service_journal_startup_probe)]
fn progress_put(offset: u32, word: u32) {
    use xm1_trace_wire::display_progress::{ALIAS, BASE};
    unsafe { core::ptr::write_volatile((ALIAS | (BASE + offset)) as *mut u32, word) }
}

/// The attach-state word a transaction found, put back once its write passed. Stock's page workers leave the word
/// detached after every raw transfer, so the next attach remounts the volume; the journal's transfers read the
/// partition boot sector and read and write its own slots inside `xm1trace.bin`'s clusters, none of which the
/// mounted volume's FAT, directory or catalog state holds.
#[cfg(file_service_journal_startup_probe)]
struct FoundAttachState(u32);

#[cfg(file_service_journal_startup_probe)]
impl FoundAttachState {
    fn take() -> Self { Self(read_word(ATTACH_STATE)) }
    fn restore(self) { write_word(ATTACH_STATE, self.0) }
}

/// Generation 2 from the seed. `ordinal` counts attach returns from 0.
#[cfg(file_service_journal_startup_probe)]
fn transact_first(receipt: &Receipt, lane: &Lane, ordinal: u32) -> Attach {
    let Some(completion) = checkpoint() else { return Attach::Unwritten; };
    let expected = completion.volume;
    let found = FoundAttachState::take();
    let Some(card) = card(expected, Some(lane)) else { return Attach::Unwritten; };
    if !read_pages(card.page, card.first, SECTORS, Some(&receipt.read_seed), expected, Some(lane))
        || !is_seed(unsafe { &*(card.page as *const [u8; BYTES]) }) {
        return Attach::Unwritten;
    }
    if receipt.phase.compare_exchange(Phase::ReadingSeed as u32, Phase::ReadingNext as u32, Release, Relaxed).is_err() {
        return Attach::Unwritten;
    }
    // The attach-retry control refuses the first attach here, after its seed read.
    if cfg!(file_service_journal_startup_refuse_first_attach) && ordinal == 0 { return Attach::Unwritten; }
    if !read_pages(card.page, card.next, SECTORS, Some(&receipt.read_next), expected, Some(lane)) { return Attach::Unwritten; }
    {
        let bytes = unsafe { &mut *(card.page as *mut [u8; BYTES]) };
        if !bytes.chunks_exact(512).zip(0xa0..=0xa7).all(|(sector, value)| sector.iter().all(|&b| b == value)) {
            return Attach::Unwritten;
        }
        let reads = [receipt.read_seed.load(Relaxed), receipt.read_next.load(Relaxed)];
        encode(&completion.sample, bytes, 2, reads, expected.capacity.0);
    }
    if volume() != Some(expected) { return Attach::Unwritten; }
    if receipt.phase.compare_exchange(Phase::ReadingNext as u32, Phase::Writing as u32, Release, Relaxed).is_err() {
        return Attach::Unwritten;
    }
    write_word(ATTACH_STATE, u32::MAX);
    lane.retained_enter(site::JOURNAL, file_service_write_pages as usize as u32);
    let raw = unsafe { file_service_write_pages(DEVICE.0, card.next.0, SECTORS.0, card.page) };
    lane.retained_return(site::JOURNAL, file_service_write_pages as usize as u32, raw);
    receipt.write_next.store(raw, Relaxed);
    let passed = raw == 0 && volume() == Some(expected);
    if passed {
        copied(found, journal_area::Written { generation: 2, build: completion.sample.build, source: card.next.0 }, card.page, expected);
        let first_volume = &XM1_JOURNAL_RING.first_volume;
        first_volume[0].store(expected.registration, Relaxed);
        first_volume[1].store(expected.capacity.0, Relaxed); on_card(2);
    }
    Attach::Written { passed }
}

/// Generation n after the slot holding n-1 read back as that generation of this build on this card.
#[cfg(file_service_journal_startup_probe)]
fn transact(receipt: &Receipt, completion: Completion, lane: Option<&Lane>, step: &Step) -> bool {
    let expected = completion.volume;
    if !same_card(expected) { return false; }
    let found = FoundAttachState::take();
    let Some(card) = card(expected, lane) else { return false; };
    let read_slot = card.lba(step.read);
    if !read_pages(card.page, read_slot, SECTORS, Some(step.read_status), expected, lane) { return false; }
    if !is_generation(unsafe { &*(card.page as *const [u8; BYTES]) }, step.previous, completion.sample.build) {
        return false;
    }
    if receipt.phase.compare_exchange(step.verifying as u32, step.writing as u32, Release, Relaxed).is_err() {
        return false;
    }
    {
        let bytes = unsafe { &mut *(card.page as *mut [u8; BYTES]) };
        let reads = [step.read_status.load(Relaxed), step.prior_status.load(Relaxed)];
        encode(&completion.sample, bytes, step.generation, reads, expected.capacity.0);
    }
    if volume() != Some(expected) { return false; }
    write_word(ATTACH_STATE, u32::MAX);
    let write_slot = card.lba(step.write);
    let raw = match lane {
        Some(lane) => {
            lane.retained_enter(step.site, file_service_write_pages as usize as u32);
            let raw = unsafe { file_service_write_pages(DEVICE.0, write_slot.0, SECTORS.0, card.page) };
            lane.retained_return(step.site, file_service_write_pages as usize as u32, raw);
            raw
        }
        None => unsafe { file_service_write_pages(DEVICE.0, write_slot.0, SECTORS.0, card.page) },
    };
    step.write_status.store(raw, Relaxed);
    let passed = raw == 0 && volume() == Some(expected);
    if passed {
        copied(found, journal_area::Written { generation: step.generation, build: completion.sample.build, source: write_slot.0 }, card.page, expected); on_card(step.generation);
    }
    passed
}

/// The copy's transfers, which leave the lane's ring to the start they would push out of it.
#[cfg(file_service_journal_startup_probe)]
struct AreaPort { page: u32, expected: Volume }

#[cfg(file_service_journal_startup_probe)]
impl AreaPort {
    #[inline(never)]
    fn mounted(&self) -> bool { volume() == Some(self.expected) }

    #[inline(never)]
    fn transfer(&self, service: unsafe extern "C" fn(u32, u32, u32, u32) -> u32, first: u32, count: Sectors) -> Result<(), RawStatus> {
        if !self.mounted() { return Err(RawStatus(0)); }
        const TICK: u32 = 0x400c0800;
        write_word(ATTACH_STATE, u32::MAX);
        let began = read_word(TICK);
        let raw = unsafe { service(DEVICE.0, first, count.0, self.page) };
        let raw = journal_area::timed(raw, read_word(TICK).wrapping_sub(began));
        if raw == 0 && self.mounted() { Ok(()) } else { Err(RawStatus(raw)) }
    }
}

#[cfg(file_service_journal_startup_probe)]
impl journal_area::Port for AreaPort {
    fn page(&mut self) -> &mut [u8; BYTES] { unsafe { &mut *(self.page as *mut [u8; BYTES]) } }
    fn read(&mut self, first: u32, count: Sectors) -> Result<(), RawStatus> { self.transfer(file_service_read_pages, first, count) }
    fn write(&mut self, first: u32) -> Result<(), RawStatus> { self.transfer(file_service_write_pages, first, SECTORS) }
    fn word(&self, at: u32) -> u32 { read_word(at | journal_area_progress::ALIAS) }
    fn set_word(&mut self, at: u32, value: u32) { write_word(at | journal_area_progress::ALIAS, value) }
}

/// The copy in the card area, then the attach state as it was found unless one of its transfers failed.
#[cfg(file_service_journal_startup_probe)]
#[inline(never)]
fn copied(found: FoundAttachState, written: journal_area::Written, page: u32, expected: Volume) {
    if journal_area::copy(&mut AreaPort { page, expected }, &written) { found.restore(); }
}

#[cfg(file_service_journal_startup_probe)]
fn read_pages(page: u32, first: Lba, count: Sectors, status: Option<&AtomicU32>, expected: Volume, lane: Option<&Lane>) -> bool {
    if volume() != Some(expected) { return false; }
    write_word(ATTACH_STATE, u32::MAX);
    let raw = match lane {
        Some(lane) => {
            lane.retained_enter(site::JOURNAL, file_service_read_pages as usize as u32);
            let raw = unsafe { file_service_read_pages(DEVICE.0, first.0, count.0, page) };
            lane.retained_return(site::JOURNAL, file_service_read_pages as usize as u32, raw);
            raw
        }
        None => unsafe { file_service_read_pages(DEVICE.0, first.0, count.0, page) },
    };
    if let Some(status) = status { status.store(raw, Relaxed); }
    raw == 0 && volume() == Some(expected)
}

#[cfg(not(file_service_journal_startup_probe))]
fn transact(completion: Completion, receipt: &Receipt) -> bool {
    let ptr = XM1_JOURNAL_WRITER_PAGE.bytes.get();
    let page = address(ptr) + DRAM_ALIAS;
    let expected = completion.volume;
    let first = {
        if expected.capacity < Sectors(65792) { return false; }
        Lba(65776)
    };
    let next = Lba(first.0 + SECTORS.0);
    if !read_playback(first, SECTORS, page, Some(&receipt.read_seed), expected) || !is_seed(unsafe { &*(page as *const [u8; BYTES]) }) {
        return false;
    }
    receipt.phase.store(Phase::ReadingNext as u32, Release);
    if !read_playback(next, SECTORS, page, Some(&receipt.read_next), expected) { return false; }
    {
        let bytes = unsafe { &mut *(page as *mut [u8; BYTES]) };
        if !bytes.chunks_exact(512).zip(0xa0..=0xa7).all(|(sector, value)| sector.iter().all(|&b| b == value)) {
            return false;
        }
        bytes.fill(0);
        bytes[..16].copy_from_slice(HEADER);
        let reads = [receipt.read_seed.load(Relaxed), receipt.read_next.load(Relaxed)];
        encode_sample(&completion.sample, bytes, reads, expected.capacity.0);
        let crc = crc32(&bytes[..CRC_AT]);
        bytes[CRC_AT..].copy_from_slice(&crc.to_le_bytes());
    }
    if volume() != Some(expected) { return false; }
    receipt.phase.store(Phase::Writing as u32, Release);
    write_word(ATTACH_STATE, u32::MAX);
    let raw = unsafe { file_service_write_pages(DEVICE.0, next.0, SECTORS.0, page) };
    receipt.write_next.store(raw, Relaxed);
    raw == 0 && volume() == Some(expected)
}

#[cfg(not(file_service_journal_startup_probe))]
fn read_playback(first: Lba, count: Sectors, page: u32, status: Option<&AtomicU32>, expected: Volume) -> bool {
    if volume() != Some(expected) { return false; }
    write_word(ATTACH_STATE, u32::MAX);
    let raw = unsafe { file_service_read_pages(DEVICE.0, first.0, count.0, page) };
    if let Some(status) = status { status.store(raw, Relaxed); }
    raw == 0 && volume() == Some(expected)
}

#[cfg(not(file_service_journal_startup_probe))]
fn encode_sample(sample: &Sample, bytes: &mut [u8; BYTES], reads: [u32; 2], capacity: u32) {
    let tick = read_word(0x400c0800);
    let words = [2, sample.build, tick, sample.preview, sample.image, reads[0], reads[1], capacity];
    for (word, out) in words.into_iter().zip(bytes[16..48].chunks_exact_mut(4)) {
        out.copy_from_slice(&word.to_le_bytes());
    }
}

#[cfg(file_service_journal_startup_probe)]
fn encode(sample: &Sample, bytes: &mut [u8; BYTES], generation: u32, reads: [u32; 2], capacity: u32) {
    bytes.fill(0); clean_data_cache();
    bytes[..16].copy_from_slice(HEADER);
    let common = [generation, sample.build, sample.tick, reads[0], reads[1], capacity];
    for (word, out) in common.into_iter().chain(sample.root).chain(sample.startup).zip(bytes[16..168].chunks_exact_mut(4)) {
        out.copy_from_slice(&word.to_le_bytes());
    }
    encode_trace(&mut bytes[TRACE_OFFSET as usize..(TRACE_OFFSET + TRACE_BYTES) as usize]);
    encode_ring(bytes);
    encode_state(&mut bytes[STATE_OFFSET as usize..(STATE_OFFSET + state::BYTES) as usize]);
    let crc = crc32(&bytes[..CRC_AT]);
    bytes[CRC_AT..].copy_from_slice(&crc.to_le_bytes());
}

/// The shared recorder's digest: per core committed, dropped, wrapped, panics and exceptions, then
/// the JPEG pending word, the recorder's magic and the summary tables' overflow counts.
#[cfg(file_service_journal_startup_probe)]
fn encode_trace(bytes: &mut [u8]) {
    let base = TRACE_BASE | DRAM_ALIAS;
    let status = |core: u32, field: u32| read_word(base + TRACE_STATUS_OFFSET + core * TRACE_STATUS_STRIDE + field);
    let mut words = [0u32; 14];
    for core in 0..2 {
        let at = 5 * core as usize;
        words[at] = status(core, STATUS_KEEP_COMMITTED);
        words[at + 1] = status(core, STATUS_KEEP_DROPPED);
        words[at + 2] = status(core, STATUS_WRAP_WRITTEN);
        words[at + 3] = status(core, STATUS_PANICS);
        words[at + 4] = read_word(base + TRACE_EXCEPTION_OFFSET + core * TRACE_EXCEPTION_STRIDE + 4);
    }
    words[10] = read_word(JPEG_PENDING | DRAM_ALIAS);
    words[11] = read_word(base);
    words[12] = XM1_JOURNAL_RING.request_overflow.load(Relaxed);
    words[13] = XM1_JOURNAL_RING.retained_overflow.load(Relaxed);
    for (word, out) in words.into_iter().zip(bytes.chunks_exact_mut(4)) {
        out.copy_from_slice(&word.to_le_bytes());
    }
}

#[cfg(file_service_journal_startup_probe)]
fn encode_ring(bytes: &mut [u8; BYTES]) {
    let ring = &XM1_JOURNAL_RING;
    let written = ring.written.load(Relaxed);
    let stored = written.min(CAPACITY);
    let dropped = written.saturating_sub(CAPACITY);
    let words = [RECORD_BYTES, CAPACITY, stored, dropped, ring.foreign.load(Relaxed),
        CLOCK_SOURCE, CLOCK_HZ, CLOCK_MODULUS];
    let header = &mut bytes[(RECORDS_OFFSET - RING_HEADER_BYTES) as usize..RECORDS_OFFSET as usize];
    for (word, out) in words.into_iter().zip(header.chunks_exact_mut(4)) {
        out.copy_from_slice(&word.to_le_bytes());
    }
    let records = unsafe { &*ring.bytes.get() };
    let length = stored as usize * RECORD_BYTES as usize;
    bytes[RECORDS_OFFSET as usize..RECORDS_OFFSET as usize + length].copy_from_slice(&records[..length]);
    let wrap_written = ring.wrap_written.load(Relaxed);
    let wrap_stored = wrap_written.min(WRAP_CAPACITY);
    let first = wrap_written - wrap_stored;
    let wrap_words = [RECORD_BYTES, WRAP_CAPACITY, first, wrap_written];
    let wrap_header = &mut bytes[WRAP_OFFSET as usize..(WRAP_OFFSET + journal::WRAP_HEADER_BYTES) as usize];
    for (word, out) in wrap_words.into_iter().zip(wrap_header.chunks_exact_mut(4)) {
        out.copy_from_slice(&word.to_le_bytes());
    }
    let wrap = unsafe { &*ring.wrap.get() };
    let start = if wrap_written >= WRAP_CAPACITY { wrap_written % WRAP_CAPACITY } else { 0 };
    let out = &mut bytes[(WRAP_OFFSET + journal::WRAP_HEADER_BYTES) as usize
        ..(WRAP_OFFSET + journal::WRAP_HEADER_BYTES + wrap_stored * RECORD_BYTES) as usize];
    for index in 0..wrap_stored {
        let at = ((start + index) % WRAP_CAPACITY) as usize * RECORD_BYTES as usize;
        let out_at = index as usize * RECORD_BYTES as usize;
        out[out_at..out_at + RECORD_BYTES as usize].copy_from_slice(&wrap[at..at + RECORD_BYTES as usize]);
    }
    encode_summary(&mut bytes[SUMMARY_OFFSET as usize..(SUMMARY_OFFSET + SUMMARY_BYTES) as usize]);
    encode_stack(&mut bytes[STACK_OFFSET as usize..(STACK_OFFSET + STACK_FIELD_BYTES) as usize]);
}

/// Task 28's stack base, size and fill; creation fills all of it with the task's id byte (`0x7221c8`).
#[cfg(file_service_journal_startup_probe)]
const TASK28_STACK: (u32, u32, u32) = (0x00a19200, 3072, 0x1c1c1c1c);

#[cfg(file_service_journal_startup_probe)]
fn encode_stack(bytes: &mut [u8]) {
    let (base, size, fill) = TASK28_STACK;
    let mut untouched = 0;
    while untouched < size && read_word(base + untouched) == fill { untouched += 4; }
    for (word, out) in [base, size, fill, untouched].into_iter().zip(bytes.chunks_exact_mut(4)) {
        out.copy_from_slice(&word.to_le_bytes());
    }
}

/// Each domain's task records, task definitions and slot creation ids (`rtos_layout` `Domain::A`, `Domain::B`).
#[cfg(file_service_journal_startup_probe)]
const DOMAINS: [(u32, u32, u32); 2] = [(0x4005_ff0c, 0x4005_beac, 0x4006_22d4), (0x400e_fecc, 0x400e_be6c, 0x400f_2294)];
#[cfg(file_service_journal_startup_probe)]
const TASK_SLOTS: u32 = 120;

/// Words of an id's task row (`journal::state::TASKS`); the stock creator fills a new stack with the id byte.
#[cfg(file_service_journal_startup_probe)]
fn task_row(id: u32) -> [u32; 6] {
    for (domain, (tasks, definitions, ids)) in DOMAINS.into_iter().enumerate() {
        for slot in 1..=TASK_SLOTS {
            if read_word(ids + 4 * (slot - 1)) != id { continue; }
            let task = tasks + 0x38 * (slot - 1);
            let definition = definitions + 0x28 * (slot - 1);
            let (size, base) = (read_word(definition + 0x10), read_word(definition + 0x14) & !DRAM_ALIAS);
            let location = (domain as u32 + 1) << 16 | slot;
            let bytes = read_word(task + 0x0c) & 0x00ff_ffff;
            if size > 0x10000 || base % 4 != 0 || base.checked_add(size).is_none_or(|end| end > state::DRAM_END) {
                return [id, location | 0x8000_0000, bytes, base, size, 0];
            }
            let fill = (id & 0xff) * 0x0101_0101;
            let mut untouched = 0;
            while untouched < size && read_word((base + untouched) | DRAM_ALIAS) == fill { untouched += 4; }
            return [id, location, bytes, base, size, untouched];
        }
    }
    [id, 0, 0, 0, 0, 0]
}

/// The highest nonzero word of the owned heap arena below its pool's 32-byte guard and end sentinel.
#[cfg(file_service_journal_startup_probe)]
fn heap_high() -> u32 {
    let (base, end) = state::HEAP_ARENA;
    let mut at = end - 64;
    while at > base {
        at -= 4;
        if read_word(at | DRAM_ALIAS) != 0 { return at; }
    }
    0
}

/// The lowest nonzero word of `[low, high)`, or 0.
#[cfg(all(file_service_journal_startup_probe, not(file_service_started)))]
fn lowest_nonzero(low: u32, high: u32) -> u32 {
    (low..high).step_by(4).find(|&at| read_word(at) != 0).unwrap_or(0)
}

/// `state::STACKS`. The first generation encoded on a core paints its `state::IRQ_PAINTED`; later ones read it.
#[cfg(all(file_service_journal_startup_probe, not(file_service_started)))]
fn stack_readings() -> [u32; 4] {
    let mut words = [0; 4];
    masked(|| {
        let core = current_core();
        let ticks = &XM1_JOURNAL_WRITER_RECEIPT.irq_paint_tick[core as usize];
        let (low, high) = state::IRQ_PAINTED;
        let painted = ticks.load(Relaxed);
        let mark = if painted == 0 {
            for at in (low..high).step_by(4) { write_word(at, state::PAINT); }
            ticks.store(read_word(TICK).max(1), Relaxed);
            high
        } else {
            (low..high).step_by(4).find(|&at| read_word(at) != state::PAINT).unwrap_or(high)
        };
        words = [core, mark, ticks.load(Relaxed), lowest_nonzero(state::FIQ_SYS_SCANNED.0, state::FIQ_SYS_SCANNED.1)];
    });
    words
}

#[cfg(file_service_journal_startup_probe)]
const _: () = assert!(STATE_OFFSET + state::BYTES == CRC_AT as u32 && journal_rows::ROWS_END == CRC_AT as u32);

#[cfg(file_service_journal_startup_probe)]
fn encode_state(bytes: &mut [u8]) {
    let mut put = |offset: u32, word: u32| bytes[offset as usize..offset as usize + 4].copy_from_slice(&word.to_le_bytes());
    put(0, state::MAGIC);
    put(state::TICK, read_word(TICK));
    for (index, address) in state::GATE_ADDRESSES.into_iter().enumerate() {
        put(state::GATE + 4 * index as u32, read_word(address | DRAM_ALIAS));
    }
    for (row, id) in state::TASK_IDS.into_iter().enumerate() {
        for (index, word) in task_row(id).into_iter().enumerate() {
            put(state::TASKS + state::TASK_ROW_BYTES * row as u32 + 4 * index as u32, word);
        }
    }
    put(state::HEAP, state::HEAP_ARENA.0);
    put(state::HEAP + 4, state::HEAP_ARENA.1);
    put(state::HEAP + 8, heap_high());
    for (index, offset) in state::PANEL_ACTOR_OFFSETS.into_iter().enumerate() {
        put(state::PANEL_ACTOR + 4 * index as u32, read_word((state::PANEL_ACTOR_BASE + offset) | DRAM_ALIAS));
    }
    let (low, high) = state::PANEL_STATE_RANGE;
    for (index, address) in (low..high).step_by(4).enumerate() {
        put(state::PANEL_STATE + 4 * index as u32, read_word(address | DRAM_ALIAS));
    }
    let mut captured = false;
    for engine in 0..2u32 {
        for (index, offset) in state::SCANOUT_RUNTIME_OFFSETS.into_iter().enumerate() {
            let at = state::SCANOUT_RUNTIME + 4 * (engine * state::SCANOUT_RUNTIME_OFFSETS.len() as u32 + index as u32);
            let word = read_word((0x9553cc + 0x58 * engine + offset) | DRAM_ALIAS);
            if at == state::SCANOUT_CONTROL_WITNESS {
                captured = word & 0xff != 0;
            }
            put(at, word);
        }
    }
    for (index, address) in state::TIMING_ADDRESSES.into_iter().enumerate() {
        put(state::TIMING + 4 * index as u32, read_word(address | DRAM_ALIAS));
    }
    let (low, high) = state::IRQ_CELLS_RANGE;
    for (index, address) in (low..high).step_by(4).enumerate() {
        put(state::IRQ_CELLS + 4 * index as u32, read_word(address | DRAM_ALIAS));
    }
    put(state::OPTIONS, read_word(state::OPTIONS_ADDRESS | DRAM_ALIAS));
    put(state::SCANOUT_CONTROL, if captured { read_word(state::SCANOUT_CONTROL_ADDRESS) } else { 0 });
    put_words(&mut put, &state::GUARD_COUNT_ADDRESSES, state::GUARD_COUNTS);
    put_words(&mut put, &state::ENGINE_SELECTION_ADDRESSES, state::ENGINE_SELECTION);
    for (index, word) in stack_readings().into_iter().enumerate() {
        put(state::STACKS + 4 * index as u32, word);
    }
    for (index, offset) in state::FRAME_RECORD_OFFSETS.into_iter().enumerate() {
        put(state::FRAME_RECORD + 4 * index as u32, read_word((state::RENDER_FRAME_RECORD + offset) | DRAM_ALIAS));
    }
    const TIMER_ROWS: [(u32, u32); 1] = [(display_progress::TIMER, display_progress::TIMER + 2 * display_progress::TIMER_ROW_BYTES)];
    copy_ranges(&mut put, display_progress::ALIAS | display_progress::BASE, &state::PROGRESS_RANGES, state::PROGRESS);
    copy_ranges(&mut put, display_progress::ALIAS | display_progress::BASE, &TIMER_ROWS, state::TIMER_PROGRESS);
    for (domain, configuration) in state::TIMER_CONFIGURATIONS.into_iter().enumerate() {
        for (index, word) in timer_kernel(configuration).into_iter().enumerate() {
            put(state::TIMER_KERNEL + 4 * (domain as u32 * state::TIMER_KERNEL_WORDS + index as u32), word);
        }
    }
    put(state::TASK_POOL_CURSOR, read_word(state::TASK_POOL_CURSOR_ADDRESS | DRAM_ALIAS));
    if read_word(queue_progress::ALIAS | queue_progress::MAGIC_WORD) == queue_progress::MAGIC {
        for (index, slot) in state::GATE_CHANNELS.into_iter().enumerate() {
            let record = state::DATA_QUEUE_CONTROLS_A + 32 * (slot - 1);
            let row = read_word(queue_progress::ALIAS | (queue_progress::BASE + queue_progress::DOMAIN + 4 * (slot - 1)));
            put(state::GATE_CHANNEL_SAMPLES + 4 * index as u32,
                read_word(record + 0x14) & 0xff | (read_word(record + 0x1c) & 0xff) << 8 | (row & 0xff) << 16 | (row >> 16).min(0xff) << 24);
        }
    }
    put(state::LAST_ERROR, read_word(state::LAST_ERROR_ADDRESS));
    put_words(&mut put, &state::CRITICAL_ADDRESSES, state::CRITICAL);
    encode_semaphores(&mut bytes[state::SEMAPHORE_NAMED as usize..state::CRITICAL as usize]);
    let skipped = copy_rows(&mut bytes[state::ROWS as usize..], &XM1_JOURNAL_WINDOWS, read_word);
    bytes[state::ROWS_SKIPPED as usize..state::ROWS as usize].copy_from_slice(&skipped.to_le_bytes());
}

/// Puts the word at each of `addresses`, through the DRAM alias, in order from `at`.
#[cfg(file_service_journal_startup_probe)]
#[inline(never)]
fn put_words(put: &mut impl FnMut(u32, u32), addresses: &[u32], mut at: u32) {
    for &address in addresses {
        put(at, read_word(address | DRAM_ALIAS));
        at += 4;
    }
}

/// Puts the words of `page`'s `ranges` in order from `at`.
#[cfg(file_service_journal_startup_probe)]
#[inline(never)]
fn copy_ranges(put: &mut impl FnMut(u32, u32), page: u32, ranges: &[(u32, u32)], mut at: u32) {
    for &(start, end) in ranges {
        let mut offset = start;
        while offset < end {
            put(at, read_word(page + offset));
            at += 4;
            offset += 4;
        }
    }
}

/// `state::SEMAPHORE_NAMED` and `state::GATE_TASK_WAITS`, into `bytes` from `state::SEMAPHORE_NAMED`.
#[cfg(file_service_journal_startup_probe)]
#[inline(never)]
fn encode_semaphores(bytes: &mut [u8]) {
    let paged = read_word(semaphore_progress::ALIAS | semaphore_progress::MAGIC_WORD) == semaphore_progress::MAGIC;
    let page = |offset: u32| if paged { read_word(semaphore_progress::ALIAS | (semaphore_progress::BASE + offset)) } else { 0 };
    let mut out = bytes.chunks_exact_mut(4);
    let mut put = |word: u32| {
        if let Some(chunk) = out.next() {
            chunk.copy_from_slice(&word.to_le_bytes());
        }
    };
    for slot in state::NAMED_SEMAPHORES {
        let control = state::SEMAPHORE_CONTROLS_A + 16 * (slot - 1);
        let head = read_word(control);
        put(read_word(control + 0x0c));
        put(read_word(state::SEMAPHORE_CONFIGS_A + 16 * (slot - 1) + 8));
        put(if head == control { 0 } else { head });
        put(page(semaphore_progress::DOMAIN + semaphore_progress::ROWS + 4 * (slot - 1)));
    }
    for id in state::GATE_TASK_IDS {
        let (state, record, waited) = match task_slot(id) {
            Some((domain, task, slot)) => (read_word(task + 0x0c) & 0x00ff_ffff, read_word(task + 0x14),
                if domain == 0 { page(semaphore_progress::LAST_WAITED + (slot - 1) / 4 * 4) >> (8 * ((slot - 1) % 4)) & 0xff } else { 0 }),
            None => (0, 0, 0),
        };
        put(state | waited << 24);
        put(record);
        put(if record == 0 { 0 } else { dram_word(record + 4) });
        put(if record == 0 { 0 } else { dram_word(record) });
    }
}

/// The domain index, task record and slot of task `id`.
#[cfg(file_service_journal_startup_probe)]
fn task_slot(id: u32) -> Option<(usize, u32, u32)> {
    for (domain, (tasks, _, ids)) in DOMAINS.into_iter().enumerate() {
        for slot in 1..=TASK_SLOTS {
            if read_word(ids + 4 * (slot - 1)) == id { return Some((domain, tasks + 0x38 * (slot - 1), slot)); }
        }
    }
    None
}

/// The word at `at`, or 0 when `at` leaves DRAM.
#[cfg(file_service_journal_startup_probe)]
fn dram_word(at: u32) -> u32 {
    if at & !DRAM_ALIAS < state::DRAM_END { read_word(at | DRAM_ALIAS) } else { 0 }
}

/// `state::TIMER_KERNEL` for one domain's configuration word.
#[cfg(file_service_journal_startup_probe)]
fn timer_kernel(configuration: u32) -> [u32; state::TIMER_KERNEL_WORDS as usize] {
    let base = dram_word(configuration);
    let words = if base == 0 { [0; 4] } else { [0x20, 0x24, 0x28, 0x2c].map(|offset| dram_word(base + offset)) };
    let nodes = words[0];
    if nodes == 0 {
        return [0; state::TIMER_KERNEL_WORDS as usize];
    }
    let count = dram_word(words[1]);
    let (expiry, entry) = if count == 0 { (0, 0) } else { (dram_word(nodes), dram_word(nodes + 4)) };
    let callback = if entry == 0 { 0 } else { dram_word(entry + 4) };
    let highest = (1..=state::TIMER_SCANNED_NODES).rev().find(|&node| dram_word(nodes + 8 * node - 4) != 0).unwrap_or(0);
    [dram_word(words[3]), dram_word(words[2]), count, expiry, entry, callback, highest]
}

#[cfg(file_service_journal_startup_probe)]
fn encode_summary(bytes: &mut [u8]) {
    let requests = XM1_JOURNAL_RING.requests.iter().filter(|row| row.code.load(Relaxed) != 0);
    let retained = XM1_JOURNAL_RING.retained.iter().filter(|row| row.target.load(Relaxed) != 0);
    let (request_count, retained_count) = (requests.clone().count() as u32, retained.clone().count() as u32);
    for (word, out) in [request_count, retained_count].into_iter().zip(bytes[..8].chunks_exact_mut(4)) {
        out.copy_from_slice(&word.to_le_bytes());
    }
    let mut at = 8;
    for row in requests {
        let words = [row.code.load(Relaxed), row.entered.load(Relaxed), row.returned.load(Relaxed), row.residue.load(Relaxed)];
        for (word, out) in words.into_iter().zip(bytes[at..at + REQUEST_ROW_BYTES as usize].chunks_exact_mut(4)) {
            out.copy_from_slice(&word.to_le_bytes());
        }
        at += REQUEST_ROW_BYTES as usize;
    }
    for row in retained {
        let words = [row.target.load(Relaxed), row.calls.load(Relaxed), row.nonzero.load(Relaxed)];
        for (word, out) in words.into_iter().zip(bytes[at..at + RETAINED_ROW_BYTES as usize].chunks_exact_mut(4)) {
            out.copy_from_slice(&word.to_le_bytes());
        }
        at += RETAINED_ROW_BYTES as usize;
    }
}

fn is_seed(bytes: &[u8; BYTES]) -> bool {
    &bytes[..16] == SEED_HEADER && bytes[16..20] == 1u32.to_le_bytes()
        && bytes[20..CRC_AT].iter().all(|&byte| byte == 0)
        && bytes[CRC_AT..] == crc32(&bytes[..CRC_AT]).to_le_bytes()
}

fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(u32::MAX, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |word, _| (word >> 1) ^ ((word & 1).wrapping_neg() & 0xedb8_8320))
    })
}

// The calls share a line with the statement before them and this stands last: the frozen journal's image carries
// the line numbers of its panics.
#[cfg(file_service_vector_switch)]
extern "C" {
    /// KD4c's step for a generation that is on the card (`vectors-a.ld`).
    fn xm1_vector_after_write(generation: u32);
}
#[cfg(file_service_vector_switch)]
fn on_card(generation: u32) { unsafe { xm1_vector_after_write(generation) } }
#[cfg(not(file_service_vector_switch))]
fn on_card(_: u32) {}

/// `state::STACKS` of an image whose loader paints the stack.
#[cfg(all(file_service_journal_startup_probe, file_service_started))]
fn stack_readings() -> [u32; 4] {
    let lowest = |(low, high): (u32, u32)| (low..high).step_by(4).find(|&at| read_word(at) != state::PAINT).unwrap_or(high);
    [current_core(), lowest(state::STARTED_IRQ_PAINTED), state::PAINTED_AT_START, lowest(state::STARTED_FAULT_PAINTED)]
}
#[cfg(file_service_state_clean)]
extern "C" {
    /// Stock `0x4263c`; a zero start or length cleans the whole data cache. It ends without a barrier.
    fn xm1_kernel_clean_data(start: u32, length: u32) -> u32;
}
/// Brings this core's cached writes to the memory that the encoders read through the alias.
#[cfg(file_service_state_clean)]
fn clean_data_cache() {
    unsafe {
        xm1_kernel_clean_data(0, 0);
        core::arch::asm!("dsb sy", options(nostack, preserves_flags));
    }
}
#[cfg(all(file_service_journal_startup_probe, not(file_service_state_clean)))]
fn clean_data_cache() {}
