use core::cell::UnsafeCell;
use core::sync::atomic::{fence, AtomicU32, Ordering::{Acquire, Relaxed, Release}};

#[cfg(not(file_service_journal_startup_probe))]
use crate::cold_receipt::{self, CompletedPlayback as Sample};
#[cfg(file_service_journal_startup_probe)]
use crate::cold_receipt;
use crate::completion::{self, ClientStatus, Media, ReadinessMode};
use crate::handles::Tag;
use crate::media_io::{Device, Sectors};
#[cfg(file_service_journal_startup_probe)]
use crate::stock::{write_byte, write_half};
use crate::stock::{address, read_byte, read_half, read_word, write_word, ATTACH_STATE};
#[cfg(file_service_journal_startup_probe)]
use xm1_trace_wire::journal::{
    self, site, CAPACITY, CLOCK_HZ, CLOCK_MODULUS, CLOCK_SOURCE, RECORDS_OFFSET, RETAINED_ROW_BYTES, RETAINED_ROWS,
    REQUEST_ROW_BYTES, REQUEST_ROWS, RING_HEADER_BYTES, SAMPLE_END, STACK_FIELD_BYTES, STACK_OFFSET, SUMMARY_BYTES,
    SUMMARY_OFFSET, TRACE_BYTES, TRACE_OFFSET, WRAP_CAPACITY, WRAP_OFFSET,
};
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
struct Lba(u32);

#[cfg(file_service_journal_startup_probe)]
#[no_mangle]
#[used]
#[link_section = ".rodata.XM1_JOURNAL_CARD_LAYOUT"]
static XM1_JOURNAL_CARD_LAYOUT: [u32; 4] = [u32::from_le_bytes(*b"SJP1"), 0, 0, 0];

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
    VerifyingFinal,
    WritingFinal,
    Final,
    VerifyingCapacity,
    WritingCapacity,
    Capacity,
    VerifyingOpen,
    WritingOpen,
    Open,
    VerifyingFirstClose,
    WritingFirstClose,
    FirstClose,
    VerifyingLastClose,
    WritingLastClose,
    Last,
    Refused,
}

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
    close_kind: AtomicU32,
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
    read_first_close: AtomicU32,
    write_first_close: AtomicU32,
    read_last_close: AtomicU32,
    write_last_close: AtomicU32,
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
    offered_tag: AtomicU32::new(0), close_kind: AtomicU32::new(0), phase: AtomicU32::new(0), attach_returns: AtomicU32::new(0),
    read_seed: AtomicU32::new(0), read_next: AtomicU32::new(0), write_next: AtomicU32::new(0), read_final: AtomicU32::new(0),
    write_final: AtomicU32::new(0), read_capacity: AtomicU32::new(0), write_capacity: AtomicU32::new(0),
    read_open: AtomicU32::new(0), write_open: AtomicU32::new(0), read_first_close: AtomicU32::new(0),
    write_first_close: AtomicU32::new(0), read_last_close: AtomicU32::new(0), write_last_close: AtomicU32::new(0),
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
    if tag == 0 { return; }
    #[cfg(file_service_journal_startup_probe)]
    let kind = if cold_receipt::first_playback_close(tag) { 1 }
        else if cold_receipt::second_playback_close(tag) { 2 } else { 0 };
    #[cfg(not(file_service_journal_startup_probe))]
    let kind = if cold_receipt::second_playback_close(tag) { 2 } else { 0 };
    if kind == 0 { return; }
    let receipt = &XM1_JOURNAL_WRITER_RECEIPT;
    receipt.offered_tag.store(tag, Release);
    #[cfg(file_service_journal_startup_probe)]
    receipt.close_kind.store(kind, Release);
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
    let kind = receipt.close_kind.load(Acquire);
    if status != 0 || kind == 0 || receipt.offered_tag.load(Acquire) != tag.word()
        || unsafe { file_service_current_task() } != u32::from(crate::routing::MEDIA_TASK) {
        return None;
    }
    let generation = if kind == 1 {
        if !cold_receipt::completed_first_close(tag) { return None; }
        6
    } else {
        cold_receipt::completed_playback(tag)?;
        7
    };
    Some(Completion { sample: sample(read_word(BUILD_WORD)), volume: volume()?, generation })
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
    let receipt = &XM1_JOURNAL_WRITER_RECEIPT;
    let generation = completion.generation;
    let (previous, verifying, writing, done) = match generation {
        6 => (Phase::Open, Phase::VerifyingFirstClose, Phase::WritingFirstClose, Phase::FirstClose),
        7 => (Phase::FirstClose, Phase::VerifyingLastClose, Phase::WritingLastClose, Phase::Last),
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
            if ordinal == 1 { return; }
            if ordinal == 0 {
                if receipt.phase.compare_exchange(Phase::Idle as u32, Phase::ReadingSeed as u32, Release, Relaxed).is_err() {
                    return;
                }
                if transact_first(receipt, lane) {
                    let _ = receipt.phase.compare_exchange(Phase::Writing as u32, Phase::Returned as u32, Release, Relaxed);
                } else {
                    refuse(&receipt.phase, Phase::ReadingSeed, Phase::Writing);
                }
            } else if ordinal == 1 {
                advance(receipt, lane, 3, Phase::Returned, Phase::VerifyingFinal, Phase::WritingFinal, Phase::Final);
            }
        }
        CAPACITY_REQUEST => advance(receipt, lane, 4, Phase::Final, Phase::VerifyingCapacity, Phase::WritingCapacity, Phase::Capacity),
        OPEN_REQUEST => advance(receipt, lane, 5, Phase::Capacity, Phase::VerifyingOpen, Phase::WritingOpen, Phase::Open),
        _ => {}
    }
}

#[cfg(file_service_journal_startup_probe)]
fn advance(receipt: &'static Receipt, lane: &Lane, generation: u32, previous: Phase, verifying: Phase, writing: Phase, done: Phase) {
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
        3 => Step { verifying: Phase::VerifyingFinal, writing: Phase::WritingFinal, generation: 3, previous: 2,
            read: Slot::Next, write: Slot::First, site: site::JOURNAL_FINAL,
            read_status: &receipt.read_final, write_status: &receipt.write_final, prior_status: &receipt.write_next },
        4 => Step { verifying: Phase::VerifyingCapacity, writing: Phase::WritingCapacity, generation: 4, previous: 3,
            read: Slot::First, write: Slot::Next, site: site::JOURNAL_PLAY,
            read_status: &receipt.read_capacity, write_status: &receipt.write_capacity, prior_status: &receipt.write_final },
        5 => Step { verifying: Phase::VerifyingOpen, writing: Phase::WritingOpen, generation: 5, previous: 4,
            read: Slot::Next, write: Slot::First, site: site::JOURNAL_PLAY,
            read_status: &receipt.read_open, write_status: &receipt.write_open, prior_status: &receipt.write_capacity },
        6 => Step { verifying: Phase::VerifyingFirstClose, writing: Phase::WritingFirstClose, generation: 6, previous: 5,
            read: Slot::First, write: Slot::Next, site: site::JOURNAL_PLAY,
            read_status: &receipt.read_first_close, write_status: &receipt.write_first_close, prior_status: &receipt.write_open },
        7 => Step { verifying: Phase::VerifyingLastClose, writing: Phase::WritingLastClose, generation: 7, previous: 6,
            read: Slot::Next, write: Slot::First, site: site::JOURNAL_PLAY,
            read_status: &receipt.read_last_close, write_status: &receipt.write_last_close, prior_status: &receipt.write_first_close },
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

#[cfg(file_service_journal_startup_probe)]
fn transact_first(receipt: &Receipt, lane: &Lane) -> bool {
    let Some(completion) = checkpoint() else { return false; };
    let expected = completion.volume;
    let Some(card) = card(expected, Some(lane)) else { return false; };
    if !read_pages(card.page, card.first, SECTORS, Some(&receipt.read_seed), expected, Some(lane))
        || !is_seed(unsafe { &*(card.page as *const [u8; BYTES]) }) {
        return false;
    }
    if receipt.phase.compare_exchange(Phase::ReadingSeed as u32, Phase::ReadingNext as u32, Release, Relaxed).is_err() {
        return false;
    }
    if !read_pages(card.page, card.next, SECTORS, Some(&receipt.read_next), expected, Some(lane)) { return false; }
    {
        let bytes = unsafe { &mut *(card.page as *mut [u8; BYTES]) };
        if !bytes.chunks_exact(512).zip(0xa0..=0xa7).all(|(sector, value)| sector.iter().all(|&b| b == value)) {
            return false;
        }
        let reads = [receipt.read_seed.load(Relaxed), receipt.read_next.load(Relaxed)];
        encode(&completion.sample, bytes, 2, reads, expected.capacity.0);
    }
    if volume() != Some(expected) { return false; }
    if receipt.phase.compare_exchange(Phase::ReadingNext as u32, Phase::Writing as u32, Release, Relaxed).is_err() {
        return false;
    }
    write_word(ATTACH_STATE, u32::MAX);
    lane.retained_enter(site::JOURNAL, file_service_write_pages as usize as u32);
    let raw = unsafe { file_service_write_pages(DEVICE.0, card.next.0, SECTORS.0, card.page) };
    lane.retained_return(site::JOURNAL, file_service_write_pages as usize as u32, raw);
    receipt.write_next.store(raw, Relaxed);
    let passed = raw == 0 && volume() == Some(expected);
    if passed {
        let first_volume = &XM1_JOURNAL_RING.first_volume;
        first_volume[0].store(expected.registration, Relaxed);
        first_volume[1].store(expected.capacity.0, Relaxed);
    }
    passed
}

/// Generation n after the slot holding n-1 read back as that generation of this build on this card.
#[cfg(file_service_journal_startup_probe)]
fn transact(receipt: &Receipt, completion: Completion, lane: Option<&Lane>, step: &Step) -> bool {
    let expected = completion.volume;
    if !same_card(expected) { return false; }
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
    raw == 0 && volume() == Some(expected)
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
    bytes.fill(0);
    bytes[..16].copy_from_slice(HEADER);
    let common = [generation, sample.build, sample.tick, reads[0], reads[1], capacity];
    for (word, out) in common.into_iter().chain(sample.root).chain(sample.startup).zip(bytes[16..168].chunks_exact_mut(4)) {
        out.copy_from_slice(&word.to_le_bytes());
    }
    encode_trace(&mut bytes[TRACE_OFFSET as usize..(TRACE_OFFSET + TRACE_BYTES) as usize]);
    encode_ring(bytes);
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
    let header = &mut bytes[SAMPLE_END as usize..RECORDS_OFFSET as usize];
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

#[cfg(file_service_journal_startup_probe)]
fn is_generation(bytes: &[u8; BYTES], generation: u32, build: u32) -> bool {
    let word = |at: usize| u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
    &bytes[..16] == HEADER && word(16) == generation && word(20) == build
        && word(SAMPLE_END as usize) == RECORD_BYTES && word(SAMPLE_END as usize + 4) == CAPACITY
        && word(SAMPLE_END as usize + 8) <= CAPACITY
        && word(WRAP_OFFSET as usize) == RECORD_BYTES && word(WRAP_OFFSET as usize + 4) == WRAP_CAPACITY
        && word(WRAP_OFFSET as usize + 8) <= word(WRAP_OFFSET as usize + 12)
        && bytes[CRC_AT..] == crc32(&bytes[..CRC_AT]).to_le_bytes()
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
