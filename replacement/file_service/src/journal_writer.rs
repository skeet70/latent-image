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
use crate::stock::{address, read_byte, read_word, write_word, ATTACH_STATE};

#[cfg(not(file_service_journal_startup_probe))]
const HEADER: &[u8; 16] = b"XM1JNL01PLAYJ001";
#[cfg(file_service_journal_startup_probe)]
const HEADER: &[u8; 16] = b"XM1JNL01BOOTJ001";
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

#[derive(Clone, Copy)]
struct Lba(u32);

#[cfg(file_service_journal_startup_probe)]
#[no_mangle]
#[used]
#[link_section = ".rodata.XM1_JOURNAL_CARD_LAYOUT"]
static XM1_JOURNAL_CARD_LAYOUT: [u32; 4] = [u32::from_le_bytes(*b"SJP1"), 0, 0, 0];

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
enum Phase { Idle, ReadingSeed, ReadingNext, Writing, Returned, Refused }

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
};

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

pub(crate) fn after_notification(completion: Completion) {
    let receipt = &XM1_JOURNAL_WRITER_RECEIPT;
    if receipt.phase.compare_exchange(Phase::Idle as u32, Phase::ReadingSeed as u32, Relaxed, Relaxed).is_err() {
        return;
    }
    let passed = transact(completion, receipt);
    receipt.phase.store(if passed { Phase::Returned } else { Phase::Refused } as u32, Release);
}

fn read(first: Lba, count: Sectors, page: u32, status: Option<&AtomicU32>, expected: Volume) -> bool {
    if volume() != Some(expected) { return false; }
    write_word(ATTACH_STATE, u32::MAX);
    let raw = unsafe { file_service_read_pages(DEVICE.0, first.0, count.0, page) };
    if let Some(status) = status { status.store(raw, Relaxed); }
    raw == 0 && volume() == Some(expected)
}

fn transact(completion: Completion, receipt: &Receipt) -> bool {
    let ptr = XM1_JOURNAL_WRITER_PAGE.bytes.get();
    let page = address(ptr) + DRAM_ALIAS;
    let expected = completion.volume;
    #[cfg(not(file_service_journal_startup_probe))]
    let first = {
        if expected.capacity < Sectors(65792) { return false; }
        Lba(65776)
    };
    #[cfg(file_service_journal_startup_probe)]
    let first = {
        let Some(layout) = PreparedLayout::load(expected.capacity) else { return false; };
        if !read(PARTITION_BOOT, Sectors(1), page, None, expected)
            || crc32(&unsafe { &*(page as *const [u8; BYTES]) }[..512]) != layout.boot_crc {
            return false;
        }
        layout.first
    };
    let next = Lba(first.0 + SECTORS.0);
    if !read(first, SECTORS, page, Some(&receipt.read_seed), expected) || !is_seed(unsafe { &*(page as *const [u8; BYTES]) }) {
        return false;
    }
    receipt.phase.store(Phase::ReadingNext as u32, Release);
    if !read(next, SECTORS, page, Some(&receipt.read_next), expected) { return false; }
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
fn encode_sample(sample: &Sample, bytes: &mut [u8; BYTES], reads: [u32; 2], capacity: u32) {
    let tick = read_word(0x400c0800);
    let words = [2, sample.build, tick, sample.preview, sample.image, reads[0], reads[1], capacity];
    for (word, out) in words.into_iter().zip(bytes[16..48].chunks_exact_mut(4)) {
        out.copy_from_slice(&word.to_le_bytes());
    }
}

#[cfg(file_service_journal_startup_probe)]
fn encode_sample(sample: &Sample, bytes: &mut [u8; BYTES], reads: [u32; 2], capacity: u32) {
    let common = [2, sample.build, sample.tick, reads[0], reads[1], capacity];
    for (word, out) in common.into_iter().chain(sample.root).chain(sample.startup).zip(bytes[16..168].chunks_exact_mut(4)) {
        out.copy_from_slice(&word.to_le_bytes());
    }
}

fn is_seed(bytes: &[u8; BYTES]) -> bool {
    &bytes[..16] == HEADER && bytes[16..20] == 1u32.to_le_bytes()
        && bytes[20..CRC_AT].iter().all(|&byte| byte == 0)
        && bytes[CRC_AT..] == crc32(&bytes[..CRC_AT]).to_le_bytes()
}

fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(u32::MAX, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |word, _| (word >> 1) ^ ((word & 1).wrapping_neg() & 0xedb8_8320))
    })
}
