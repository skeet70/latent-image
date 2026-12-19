use core::ptr::read_volatile;
use core::sync::atomic::{AtomicU32, Ordering::{Acquire, Relaxed, Release}};

use crate::completion::RawStatus;
use crate::handles::{FileIndex, Tag};
use crate::workers::{Name, OpenMode};

#[repr(u32)]
#[derive(Clone, Copy)]
enum Phase { Open = 1, Reading = 2, Returned = 3, Closed = 4 }

#[repr(u32)]
enum Refusal { Reopen = 1, WrongHandle = 2, BadPosition = 3, BadSpan = 4, Read = 5, Close = 6, Redirect = 7, Mutation = 8, Exhausted = 9 }

#[repr(C)]
struct Row {
    phase: AtomicU32,
    index: AtomicU32,
    path_low: AtomicU32,
    path_high: AtomicU32,
    offset: AtomicU32,
    buffer: AtomicU32,
    requested: AtomicU32,
    returned: AtomicU32,
}

impl Row {
    const fn new() -> Self {
        Self { phase: AtomicU32::new(0), index: AtomicU32::new(0), path_low: AtomicU32::new(0),
            path_high: AtomicU32::new(0), offset: AtomicU32::new(0), buffer: AtomicU32::new(0),
            requested: AtomicU32::new(0), returned: AtomicU32::new(0) }
    }

    fn at(&self, phase: Phase) -> bool { self.phase.load(Acquire) == phase as u32 }

    fn publish(&self, phase: Phase) { self.phase.store(phase as u32, Release); }
}

#[repr(C, align(32))]
struct FileReceipt {
    magic: AtomicU32,
    build: AtomicU32,
    count: AtomicU32,
    active: AtomicU32,
    tag: AtomicU32,
    cursor: AtomicU32,
    fault: AtomicU32,
    reserved: AtomicU32,
    rows: [Row; 2],
}

#[unsafe(no_mangle)]
#[unsafe(link_section = ".bss.XM1_COLD_FILE_RECEIPT")]
static XM1_COLD_FILE_RECEIPT: FileReceipt = FileReceipt {
    magic: AtomicU32::new(0), build: AtomicU32::new(0), count: AtomicU32::new(0), active: AtomicU32::new(0),
    tag: AtomicU32::new(0), cursor: AtomicU32::new(0), fault: AtomicU32::new(0), reserved: AtomicU32::new(0),
    rows: [Row::new(), Row::new()],
};

const _: () = assert!(core::mem::size_of::<FileReceipt>() == 96);
const ALIAS: usize = 0x4000_0000;
const BUILD_WORD: *const u32 = 0x40ac_a410 as *const u32;
const MAGIC: u32 = u32::from_le_bytes(*b"XMF1");

// Task 0x1c is the sole writer. Readers use the uncached alias and the release-published phases.
fn ledger() -> &'static FileReceipt {
    let linked = core::ptr::addr_of!(XM1_COLD_FILE_RECEIPT) as usize;
    unsafe { &*((linked + ALIAS) as *const FileReceipt) }
}

impl FileReceipt {
    fn refuse(&self, fault: Refusal) {
        if self.fault.load(Relaxed) == 0 { self.fault.store(fault as u32, Release); }
    }

    fn active(&self, tag: Tag, index: FileIndex) -> Option<&Row> {
        let i = self.active.load(Relaxed).checked_sub(1)? as usize;
        let row = self.rows.get(i)?;
        if self.tag.load(Relaxed) != tag.word() || row.index.load(Relaxed) != index.0 {
            self.refuse(Refusal::WrongHandle);
            return None;
        }
        Some(row)
    }
}

fn path_key(name: &Name) -> Option<u64> {
    let end = name.iter().position(|&byte| byte == 0)?;
    if end == 0 { return None; }
    Some(name[..end].iter().fold(0xcbf2_9ce4_8422_2325u64, |hash, &byte|
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)))
}

pub(crate) fn opened(tag: Tag, index: FileIndex, name: &Name, mode: Option<OpenMode>, raw: RawStatus, status: u32) {
    let state = ledger();
    if raw != RawStatus(0) || status != 0 { return; }
    if mode != Some(OpenMode(b'r')) { state.refuse(Refusal::Mutation); return; }
    let Some(key) = path_key(name) else { state.refuse(Refusal::Reopen); return; };
    if state.active.load(Relaxed) != 0 { state.refuse(Refusal::Reopen); return; }
    let count = state.count.load(Relaxed);
    let Some(row) = state.rows.get(count as usize) else { state.refuse(Refusal::Exhausted); return; };
    if count == 0 {
        state.build.store(unsafe { read_volatile(BUILD_WORD) }, Relaxed);
        state.magic.store(MAGIC, Relaxed);
    }
    row.index.store(index.0, Relaxed);
    row.path_low.store(key as u32, Relaxed);
    row.path_high.store((key >> 32) as u32, Relaxed);
    state.tag.store(tag.word(), Relaxed);
    state.cursor.store(0, Relaxed);
    state.active.store(count + 1, Relaxed);
    row.publish(Phase::Open);
    state.count.store(count + 1, Release);
}

pub(crate) fn seek(tag: Tag, index: FileIndex, origin: u32, low: u32, high: u32, status: u32) {
    let state = ledger();
    let Some(row) = state.active(tag, index) else { return; };
    if status != 0 || origin != 0 || high != 0 || !row.at(Phase::Open) {
        state.refuse(Refusal::BadPosition);
        return;
    }
    state.cursor.store(low, Relaxed);
}

pub(crate) struct PendingRead(&'static Row);

pub(crate) fn reading(tag: Tag, index: FileIndex, buffer: u32, length: u32) -> Option<PendingRead> {
    let state = ledger();
    let row = state.active(tag, index)?;
    let offset = state.cursor.load(Relaxed);
    let physical = match buffer {
        0..=0x1fff_ffff => buffer,
        0x4000_0000..=0x5fff_ffff => buffer - 0x4000_0000,
        _ => { state.refuse(Refusal::BadSpan); return None; }
    };
    if !row.at(Phase::Open) || length == 0 || offset.checked_add(length).is_none()
        || physical.checked_add(length).is_none_or(|end| end > 0x2000_0000) {
        state.refuse(Refusal::BadSpan);
        return None;
    }
    row.offset.store(offset, Relaxed);
    row.buffer.store(physical, Relaxed);
    row.requested.store(length, Relaxed);
    row.publish(Phase::Reading);
    Some(PendingRead(row))
}

pub(crate) fn returned(pending: PendingRead, count: u32, raw: RawStatus, status: u32) {
    let row = pending.0;
    row.returned.store(count, Relaxed);
    if raw != RawStatus(0) || status != 0 || count != row.requested.load(Relaxed) {
        ledger().refuse(Refusal::Read);
        return;
    }
    row.publish(Phase::Returned);
}

pub(crate) fn closed(tag: Tag, index: FileIndex, status: u32) {
    let state = ledger();
    let Some(row) = state.active(tag, index) else { return; };
    state.active.store(0, Relaxed);
    if status != 0 || !row.at(Phase::Returned) { state.refuse(Refusal::Close); return; }
    row.publish(Phase::Closed);
}

#[cfg(file_service_journal_write_probe)]
pub(crate) struct CompletedPlayback {
    pub(crate) build: u32,
    pub(crate) preview: u32,
    pub(crate) image: u32,
}

/// The first PLAY close's request: one open row returned, the other not yet opened.
#[cfg(file_service_journal_write_probe)]
pub(crate) fn first_playback_close(tag: u32) -> bool {
    let state = ledger();
    state.count.load(Acquire) == 1 && state.active.load(Relaxed) == 1
        && state.tag.load(Relaxed) == tag && state.rows[0].at(Phase::Returned)
        && state.fault.load(Acquire) == 0
}

/// The first PLAY close returned: one closed row and no active row.
#[cfg(file_service_journal_write_probe)]
pub(crate) fn completed_first_close(tag: Tag) -> bool {
    let state = ledger();
    state.count.load(Acquire) == 1 && state.active.load(Relaxed) == 0
        && state.tag.load(Relaxed) == tag.word() && state.rows[0].at(Phase::Closed)
        && state.fault.load(Acquire) == 0
}

#[cfg(file_service_journal_write_probe)]
pub(crate) fn second_playback_close(tag: u32) -> bool {
    let state = ledger();
    state.count.load(Acquire) == 2 && state.active.load(Relaxed) == 2
        && state.tag.load(Relaxed) == tag && state.rows[1].at(Phase::Returned)
        && state.rows[0].at(Phase::Closed) && state.fault.load(Acquire) == 0
}

#[cfg(file_service_journal_write_probe)]
pub(crate) fn completed_playback(tag: Tag) -> Option<CompletedPlayback> {
    let state = ledger();
    let [preview, image] = &state.rows;
    if !image.at(Phase::Closed) || !preview.at(Phase::Closed) || state.count.load(Acquire) != 2
        || state.active.load(Relaxed) != 0 || state.tag.load(Relaxed) != tag.word()
        || state.fault.load(Acquire) != 0
        || preview.path_low.load(Relaxed) != image.path_low.load(Relaxed)
        || preview.path_high.load(Relaxed) != image.path_high.load(Relaxed) {
        return None;
    }
    Some(CompletedPlayback { build: state.build.load(Relaxed), preview: preview.returned.load(Relaxed), image: image.returned.load(Relaxed) })
}

pub(crate) fn redirected() { ledger().refuse(Refusal::Redirect); }
pub(crate) fn mutation() { ledger().refuse(Refusal::Mutation); }
