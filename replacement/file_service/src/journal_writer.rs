use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU32, Ordering::{Acquire, Relaxed, Release}};

use crate::cold_receipt::{self, CompletedPlayback};
use crate::completion::{self, ClientStatus, Media, ReadinessMode};
use crate::handles::Tag;
use crate::media_io::{Device, Sectors};
use crate::stock::{address, read_byte, read_word, write_word, ATTACH_STATE};

const HEADER: &[u8; 16] = b"XM1JNL01PLAYJ001";
const BYTES: usize = 4096;
const CRC_AT: usize = BYTES - 4;
const SECTORS: Sectors = Sectors(8);
const DEVICE: Device = Device(0);
const CONTEXT: u32 = 0x42163800;
const DRAM_ALIAS: u32 = 0x40000000;
pub(crate) const PLAY_CLOSE_CALLBACK: u32 = 0x0121a988;

#[derive(Clone, Copy)]
enum Slot { Seed, Next }

impl Slot {
    fn first_sector(self) -> u32 {
        match self { Self::Seed => 65776, Self::Next => 65784 }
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

#[repr(C)]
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

#[no_mangle]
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
    capacity: u32,
}

fn volume() -> Option<Volume> {
    if read_word(0x910204) != CONTEXT || read_word(CONTEXT + 0x114) != DEVICE.0
        || read_word(0x917f6c) != 6 || read_word(0x95c9a4) != DEVICE.0
        || read_word(0x9738c8) != 6 {
        return None;
    }
    let registration = read_word(0x95c998);
    let capacity = read_word(CONTEXT + 0x16c50);
    let flags = read_byte(CONTEXT + 0x16bd8);
    (registration != 0 && u64::from(capacity) >= u64::from(Slot::Next.first_sector()) + u64::from(SECTORS.0)
        && completion::readiness(Media::Present { flags }, ReadinessMode(1)).status == ClientStatus::OK)
        .then_some(Volume { registration, capacity })
}

pub(crate) fn offer(tag: u32) {
    if tag != 0 && cold_receipt::second_playback_close(tag) {
        let receipt = &XM1_JOURNAL_WRITER_RECEIPT;
        let _ = receipt.offered_tag.compare_exchange(0, tag, Release, Relaxed);
    }
}

pub(crate) struct CloseCompletion { sample: CompletedPlayback, volume: Volume }

pub(crate) fn closing(tag: Tag, status: u32) -> Option<CloseCompletion> {
    let receipt = &XM1_JOURNAL_WRITER_RECEIPT;
    if status != 0 || receipt.offered_tag.load(Acquire) != tag.word()
        || unsafe { file_service_current_task() } != u32::from(crate::routing::MEDIA_TASK) {
        return None;
    }
    Some(CloseCompletion { sample: cold_receipt::completed_playback(tag)?, volume: volume()? })
}

pub(crate) fn after_notification(completion: CloseCompletion) {
    let receipt = &XM1_JOURNAL_WRITER_RECEIPT;
    if receipt.phase.compare_exchange(Phase::Idle as u32, Phase::ReadingSeed as u32, Relaxed, Relaxed).is_err() {
        return;
    }
    let passed = transact(completion, receipt);
    receipt.phase.store(if passed { Phase::Returned } else { Phase::Refused } as u32, Release);
}

fn read(slot: Slot, page: u32, status: &AtomicU32, expected: Volume) -> bool {
    if volume() != Some(expected) { return false; }
    write_word(ATTACH_STATE, u32::MAX);
    let raw = unsafe { file_service_read_pages(DEVICE.0, slot.first_sector(), SECTORS.0, page) };
    status.store(raw, Relaxed);
    raw == 0 && volume() == Some(expected)
}

fn transact(completion: CloseCompletion, receipt: &Receipt) -> bool {
    let ptr = XM1_JOURNAL_WRITER_PAGE.bytes.get();
    let page = address(ptr) + DRAM_ALIAS;
    let expected = completion.volume;
    if !read(Slot::Seed, page, &receipt.read_seed, expected) || !is_seed(unsafe { &*(page as *const [u8; BYTES]) }) {
        return false;
    }
    receipt.phase.store(Phase::ReadingNext as u32, Release);
    if !read(Slot::Next, page, &receipt.read_next, expected) { return false; }
    {
        let bytes = unsafe { &mut *(page as *mut [u8; BYTES]) };
        if !bytes.chunks_exact(512).zip(0xa0..=0xa7).all(|(sector, value)| sector.iter().all(|&b| b == value)) {
            return false;
        }
        let sample = completion.sample;
        let tick = read_word(0x400c0800);
        bytes.fill(0);
        bytes[..16].copy_from_slice(HEADER);
        let reads = [receipt.read_seed.load(Relaxed), receipt.read_next.load(Relaxed)];
        for (word, out) in [2, sample.build, tick, sample.preview, sample.image, reads[0], reads[1], expected.capacity]
            .into_iter().zip(bytes[16..48].chunks_exact_mut(4)) {
            out.copy_from_slice(&word.to_le_bytes());
        }
        let crc = crc32(&bytes[..CRC_AT]);
        bytes[CRC_AT..].copy_from_slice(&crc.to_le_bytes());
    }
    if volume() != Some(expected) { return false; }
    receipt.phase.store(Phase::Writing as u32, Release);
    write_word(ATTACH_STATE, u32::MAX);
    let raw = unsafe { file_service_write_pages(DEVICE.0, Slot::Next.first_sector(), SECTORS.0, page) };
    receipt.write_next.store(raw, Relaxed);
    raw == 0 && volume() == Some(expected)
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
