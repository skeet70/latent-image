use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU32, Ordering::{Relaxed, Release}};
#[cfg(not(file_service_journal_startup_probe))]
use core::sync::atomic::Ordering::Acquire;

#[cfg(not(file_service_journal_startup_probe))]
use crate::cold_receipt::{self, CompletedPlayback as Sample};
use crate::completion::{self, ClientStatus, Media, ReadinessMode};
#[cfg(not(file_service_journal_startup_probe))]
use crate::handles::Tag;
use crate::media_io::{Device, Sectors};
use crate::stock::{address, read_byte, read_half, read_word, write_word, ATTACH_STATE};
#[cfg(file_service_journal_startup_probe)]
use xm1_trace_wire::journal::{
    self, site, CAPACITY, CLOCK_HZ, CLOCK_MODULUS, CLOCK_SOURCE, RECORDS_OFFSET, RETAINED_ROW_BYTES, RETAINED_ROWS,
    REQUEST_ROW_BYTES, REQUEST_ROWS, RING_HEADER_BYTES, SAMPLE_END, STACK_FIELD_BYTES, STACK_OFFSET, SUMMARY_BYTES,
    SUMMARY_OFFSET,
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
#[cfg(not(file_service_journal_startup_probe))]
pub(crate) const PLAY_CLOSE_CALLBACK: u32 = 0x0121a988;
#[cfg(file_service_journal_startup_probe)]
pub(crate) const STARTUP_ATTACH_CALLBACK: u32 = 0x00de9128;
#[cfg(file_service_journal_startup_probe)]
const CAPACITY_REQUEST: u16 = 0x2c26;

#[derive(Clone, Copy)]
struct Lba(u32);

#[cfg(file_service_journal_startup_probe)]
#[no_mangle]
#[used]
#[link_section = ".rodata.XM1_JOURNAL_CARD_LAYOUT"]
static XM1_JOURNAL_CARD_LAYOUT: [u32; 4] = [u32::from_le_bytes(*b"SJP1"), 0, 0, 0];

/// Control builds: `JCK1` omits transaction 2, `JVR1` makes its B verification expect another build.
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
struct Receipt {
    offered_tag: AtomicU32,
    phase: AtomicU32,
    read_seed: AtomicU32,
    read_next: AtomicU32,
    write_next: AtomicU32,
    #[cfg(file_service_journal_startup_probe)]
    read_final: AtomicU32,
    #[cfg(file_service_journal_startup_probe)]
    write_final: AtomicU32,
}

#[no_mangle]
#[link_section = ".bss.XM1_JOURNAL_WRITER_PAGE"]
static XM1_JOURNAL_WRITER_PAGE: Page = Page { prefix: 0, bytes: UnsafeCell::new([0; BYTES]) };

#[cfg_attr(not(file_service_journal_startup_probe), no_mangle)]
#[cfg_attr(file_service_journal_startup_probe, export_name = "XM1_JOURNAL_STARTUP_RECEIPT")]
#[link_section = ".bss.XM1_JOURNAL_WRITER_RECEIPT"]
static XM1_JOURNAL_WRITER_RECEIPT: Receipt = Receipt {
    offered_tag: AtomicU32::new(0), phase: AtomicU32::new(0), read_seed: AtomicU32::new(0),
    read_next: AtomicU32::new(0), write_next: AtomicU32::new(0),
    #[cfg(file_service_journal_startup_probe)]
    read_final: AtomicU32::new(0),
    #[cfg(file_service_journal_startup_probe)]
    write_final: AtomicU32::new(0),
};

#[cfg(file_service_journal_startup_probe)]
const RING_BYTES: usize = (CAPACITY * RECORD_BYTES) as usize;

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
    dropped: AtomicU32,
    foreign: AtomicU32,
    /// Transaction 1's registration and capacity, stored when it returns.
    first_volume: [AtomicU32; 2],
    bytes: UnsafeCell<[u8; RING_BYTES]>,
    requests: [RequestRow; REQUEST_ROWS as usize],
    retained: [RetainedRow; RETAINED_ROWS as usize],
}

#[cfg(file_service_journal_startup_probe)]
unsafe impl Sync for Ring {}

#[cfg(file_service_journal_startup_probe)]
#[link_section = ".bss.XM1_JOURNAL_RING"]
static XM1_JOURNAL_RING: Ring = Ring {
    written: AtomicU32::new(0), stored: AtomicU32::new(0), dropped: AtomicU32::new(0), foreign: AtomicU32::new(0),
    first_volume: [AtomicU32::new(0), AtomicU32::new(0)],
    bytes: UnsafeCell::new([0; RING_BYTES]), requests: request_rows(), retained: retained_rows(),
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
        if unsafe { file_service_current_task() } != u32::from(crate::routing::MEDIA_TASK) {
            XM1_JOURNAL_RING.foreign.fetch_add(1, Relaxed);
            return Lane { code, source, valid: false };
        }
        let lane = Lane { code, source, valid: true };
        lane.push(site::WORKER, Kind::OwnedEnter, packed(code, source), header);
        lane.summary_request(code, true, 0);
        lane
    }

    pub(crate) fn code(&self) -> u16 { self.code }

    pub(crate) fn owned_return(&self, residue: u32) {
        self.push(site::WORKER, Kind::OwnedReturn, packed(self.code, self.source), residue);
        self.summary_request(self.code, false, residue);
    }

    pub(crate) fn retained_enter(&self, site: u16, target: u32) {
        self.push(site, Kind::RetainedEnter, target, 0);
        self.summary_retained(target, true, 0);
    }

    pub(crate) fn retained_return(&self, site: u16, target: u32, result: u32) {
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
            XM1_JOURNAL_RING.dropped.fetch_add(1, Relaxed);
        }
    }

    fn summary_request(&self, code: u16, entered: bool, residue: u32) {
        if !self.valid { return; }
        let rows = &XM1_JOURNAL_RING.requests;
        let code = u32::from(code);
        let row = rows.iter().find(|row| row.code.load(Relaxed) == code)
            .or_else(|| rows.iter().find(|row| row.code.load(Relaxed) == 0));
        let Some(row) = row else { return; };
        row.code.store(code, Relaxed);
        if entered { row.entered.fetch_add(1, Relaxed); }
        else { row.returned.fetch_add(1, Relaxed); row.residue.store(residue, Relaxed); }
    }

    fn summary_retained(&self, target: u32, call: bool, result: u32) {
        if !self.valid { return; }
        let rows = &XM1_JOURNAL_RING.retained;
        let row = rows.iter().find(|row| row.target.load(Relaxed) == target)
            .or_else(|| rows.iter().find(|row| row.target.load(Relaxed) == 0));
        let Some(row) = row else { return; };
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

#[cfg(not(file_service_journal_startup_probe))]
pub(crate) fn offer(tag: u32) {
    if tag != 0 && cold_receipt::second_playback_close(tag) {
        let receipt = &XM1_JOURNAL_WRITER_RECEIPT;
        let _ = receipt.offered_tag.compare_exchange(0, tag, Release, Relaxed);
    }
}

pub(crate) struct Completion { sample: Sample, volume: Volume }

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
struct Sample {
    build: u32,
    tick: u32,
    root: [u32; 16],
    startup: [u32; 16],
}

#[cfg(file_service_journal_startup_probe)]
pub(crate) fn startup_checkpoint() -> Option<Completion> {
    if unsafe { file_service_current_task() } != u32::from(crate::routing::MEDIA_TASK) {
        return None;
    }
    let volume = volume()?;
    const ROOT: u32 = 0x40aca760;
    const APP: u32 = 0x40aca9c0;
    let root = core::array::from_fn(|i| read_word(ROOT + 4 * i as u32));
    let startup = core::array::from_fn(|i| read_word(APP + 4 * i as u32));
    if root[0] != 11 || root[1] != 1 || root[14] != 1
        || startup[0] != 16 || startup[1] != 1 || startup[8] != 4
        || read_word(ROOT) != root[0] || read_word(APP + 40) != startup[10] {
        return None;
    }
    let build = read_word(0x40aca410);
    let tick = read_word(0x400c0800);
    Some(Completion { sample: Sample { build, tick, root, startup }, volume })
}

#[cfg(file_service_journal_startup_probe)]
pub(crate) fn after_notification(completion: Completion, lane: &Lane) {
    let receipt = &XM1_JOURNAL_WRITER_RECEIPT;
    if receipt.phase.compare_exchange(Phase::Idle as u32, Phase::ReadingSeed as u32, Relaxed, Relaxed).is_err() {
        return;
    }
    if !transact_first(completion, receipt, lane) {
        let _ = receipt.phase.compare_exchange(receipt.phase.load(Relaxed), Phase::Refused as u32, Release, Relaxed);
    }
}

#[cfg(not(file_service_journal_startup_probe))]
pub(crate) fn after_notification(completion: Completion) {
    let receipt = &XM1_JOURNAL_WRITER_RECEIPT;
    if receipt.phase.compare_exchange(Phase::Idle as u32, Phase::ReadingSeed as u32, Relaxed, Relaxed).is_err() {
        return;
    }
    let passed = transact(completion, receipt);
    receipt.phase.store(if passed { Phase::Returned } else { Phase::Refused } as u32, Release);
}

#[cfg(file_service_journal_startup_probe)]
pub(crate) fn after_worker_return(lane: &Lane) {
    if !lane.valid || lane.code() != CAPACITY_REQUEST { return; }
    #[cfg(file_service_journal_startup_checkpoint)]
    return;
    let receipt = &XM1_JOURNAL_WRITER_RECEIPT;
    if receipt.phase.compare_exchange(Phase::Returned as u32, Phase::VerifyingB as u32, Release, Relaxed).is_err() {
        return;
    }
    if transact_final(receipt, lane) {
        let _ = receipt.phase.compare_exchange(Phase::WritingFinal as u32, Phase::Final as u32, Release, Relaxed);
    } else {
        let _ = receipt.phase.compare_exchange(Phase::VerifyingB as u32, Phase::Refused as u32, Release, Relaxed)
            .or_else(|_| receipt.phase.compare_exchange(Phase::WritingFinal as u32, Phase::Refused as u32, Release, Relaxed));
    }
}

#[cfg(file_service_journal_startup_probe)]
fn transact_first(completion: Completion, receipt: &Receipt, lane: &Lane) -> bool {
    let ptr = XM1_JOURNAL_WRITER_PAGE.bytes.get();
    let page = address(ptr) + DRAM_ALIAS;
    let expected = completion.volume;
    let Some(layout) = PreparedLayout::load(expected.capacity) else { return false; };
    if !read(PARTITION_BOOT, Sectors(1), page, None, expected, lane)
        || crc32(&unsafe { &*(page as *const [u8; BYTES]) }[..512]) != layout.boot_crc {
        return false;
    }
    let first = layout.first;
    let next = Lba(first.0 + SECTORS.0);
    if !read(first, SECTORS, page, Some(&receipt.read_seed), expected, lane)
        || !is_seed(unsafe { &*(page as *const [u8; BYTES]) }) {
        return false;
    }
    if receipt.phase.compare_exchange(Phase::ReadingSeed as u32, Phase::ReadingNext as u32, Release, Relaxed).is_err() {
        return false;
    }
    if !read(next, SECTORS, page, Some(&receipt.read_next), expected, lane) { return false; }
    {
        let bytes = unsafe { &mut *(page as *mut [u8; BYTES]) };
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
    let raw = unsafe { file_service_write_pages(DEVICE.0, next.0, SECTORS.0, page) };
    lane.retained_return(site::JOURNAL, file_service_write_pages as usize as u32, raw);
    receipt.write_next.store(raw, Relaxed);
    let passed = raw == 0 && volume() == Some(expected);
    if passed {
        let first_volume = &XM1_JOURNAL_RING.first_volume;
        first_volume[0].store(expected.registration, Relaxed);
        first_volume[1].store(expected.capacity.0, Relaxed);
        let _ = receipt.phase.compare_exchange(Phase::Writing as u32, Phase::Returned as u32, Release, Relaxed);
    }
    passed
}

#[cfg(file_service_journal_startup_probe)]
fn transact_final(receipt: &Receipt, lane: &Lane) -> bool {
    let Some(completion) = startup_checkpoint() else { return false; };
    let expected = completion.volume;
    let first_volume = &XM1_JOURNAL_RING.first_volume;
    if expected.registration != first_volume[0].load(Relaxed) || expected.capacity.0 != first_volume[1].load(Relaxed) {
        return false;
    }
    let Some(layout) = PreparedLayout::load(expected.capacity) else { return false; };
    let ptr = XM1_JOURNAL_WRITER_PAGE.bytes.get();
    let page = address(ptr) + DRAM_ALIAS;
    if !read(PARTITION_BOOT, Sectors(1), page, None, expected, lane)
        || crc32(&unsafe { &*(page as *const [u8; BYTES]) }[..512]) != layout.boot_crc {
        return false;
    }
    let first = layout.first;
    let next = Lba(first.0 + SECTORS.0);
    if !read(next, SECTORS, page, Some(&receipt.read_final), expected, lane) { return false; }
    #[cfg(not(file_service_journal_startup_verify_refusal))]
    let build = completion.sample.build;
    #[cfg(file_service_journal_startup_verify_refusal)]
    let build = completion.sample.build ^ 1;
    if !is_generation_two(unsafe { &*(page as *const [u8; BYTES]) }, build) { return false; }
    if receipt.phase.compare_exchange(Phase::VerifyingB as u32, Phase::WritingFinal as u32, Release, Relaxed).is_err() {
        return false;
    }
    {
        let bytes = unsafe { &mut *(page as *mut [u8; BYTES]) };
        let statuses = [receipt.read_final.load(Relaxed), receipt.write_next.load(Relaxed)];
        encode(&completion.sample, bytes, 3, statuses, expected.capacity.0);
    }
    if volume() != Some(expected) { return false; }
    write_word(ATTACH_STATE, u32::MAX);
    lane.retained_enter(site::JOURNAL_FINAL, file_service_write_pages as usize as u32);
    let raw = unsafe { file_service_write_pages(DEVICE.0, first.0, SECTORS.0, page) };
    lane.retained_return(site::JOURNAL_FINAL, file_service_write_pages as usize as u32, raw);
    receipt.write_final.store(raw, Relaxed);
    raw == 0 && volume() == Some(expected)
}

#[cfg(file_service_journal_startup_probe)]
fn read(first: Lba, count: Sectors, page: u32, status: Option<&AtomicU32>, expected: Volume, lane: &Lane) -> bool {
    if volume() != Some(expected) { return false; }
    write_word(ATTACH_STATE, u32::MAX);
    lane.retained_enter(site::JOURNAL, file_service_read_pages as usize as u32);
    let raw = unsafe { file_service_read_pages(DEVICE.0, first.0, count.0, page) };
    lane.retained_return(site::JOURNAL, file_service_read_pages as usize as u32, raw);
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
    encode_ring(bytes);
    let crc = crc32(&bytes[..CRC_AT]);
    bytes[CRC_AT..].copy_from_slice(&crc.to_le_bytes());
}

#[cfg(file_service_journal_startup_probe)]
fn encode_ring(bytes: &mut [u8; BYTES]) {
    let ring = &XM1_JOURNAL_RING;
    let stored = ring.stored.load(Relaxed).min(CAPACITY);
    let words = [RECORD_BYTES, CAPACITY, stored, ring.dropped.load(Relaxed), ring.foreign.load(Relaxed),
        CLOCK_SOURCE, CLOCK_HZ, CLOCK_MODULUS];
    let header = &mut bytes[SAMPLE_END as usize..RECORDS_OFFSET as usize];
    for (word, out) in words.into_iter().zip(header.chunks_exact_mut(4)) {
        out.copy_from_slice(&word.to_le_bytes());
    }
    let records = unsafe { &*ring.bytes.get() };
    let length = stored as usize * RECORD_BYTES as usize;
    bytes[RECORDS_OFFSET as usize..RECORDS_OFFSET as usize + length].copy_from_slice(&records[..length]);
    encode_summary(&mut bytes[SUMMARY_OFFSET as usize..SUMMARY_OFFSET as usize + SUMMARY_BYTES as usize]);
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
fn is_generation_two(bytes: &[u8; BYTES], build: u32) -> bool {
    let word = |at: usize| u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
    &bytes[..16] == HEADER && word(16) == 2 && word(20) == build
        && word(SAMPLE_END as usize) == RECORD_BYTES && word(SAMPLE_END as usize + 4) == CAPACITY
        && word(SAMPLE_END as usize + 8) <= CAPACITY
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
