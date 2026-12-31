//! Gathers a picture's files as they are saved and settles its [`Report`] before the recording task learns of its end.

use super::device_reset::any_device_lost;
use super::picture_order_stock::{holds_condition, picture_record, with_critical, PICTURES};
use super::picture_report::{Files, Loss, Name, Report};
use super::shared::{Address32, ByteOffset};
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU32, Ordering::{Relaxed, Release}};

unsafe extern "C" {
    /// The body of `0xe77888`, which reports the closed files to the recording task.
    fn xm1_develop_files_ended_stock(picture: u32);
    /// [`Report`], in the order of its fields.
    static xm1_develop_picture_report: [AtomicU32; 4];
    /// The last pictures ended, a picture at its place in the count of `last`.
    static xm1_develop_picture_lines: [Line; 8];
    /// The free objects of a group.
    fn xm1_pipeline_objects_free(group: u32) -> u32;
}

/// The picture's number as in `0x136a`; `files` as in [`Report::loss`], without a reason when nothing is missing.
#[repr(C)]
struct Line {
    serial: AtomicU32,
    files: AtomicU32,
    name: AtomicU32,
}

const RAW_FRAMES: u32 = 20;
const STILL_WORK: u32 = 22;

const SERIAL: ByteOffset = ByteOffset(0x214);
/// The path of the last file the save machine opened.
const SAVED_PATH: Address32 = Address32(0x014d_dba8);
/// The card writer's reason. Without that writer stock's code lies here, which is no reason.
const CARD_LOSS: Address32 = Address32(0x00f2_57b0);
const SAVE_NEEDS_CHECK: i32 = 3;

const DUE_JPEG: u32 = 13;
const DUE_SECOND_JPEG: u32 = 14;
const DUE_RAF: u32 = 15;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SavedFile {
    Jpeg,
    SecondJpeg,
    Raf,
}

impl SavedFile {
    /// The request of the save step does not tell the files apart: with a RAF the JPEG is asked for as the second one.
    pub(crate) fn of_operation(number: u32) -> Self {
        match number {
            47 => Self::SecondJpeg,
            48 => Self::Raf,
            _ => Self::Jpeg,
        }
    }
}

#[derive(Clone, Copy)]
struct Entry {
    serial: u32,
    jpeg: bool,
    second_jpeg: bool,
    raf: bool,
    settled: bool,
    name: Name,
    loss: Option<Loss>,
}

const EMPTY: Entry = Entry { serial: 0, jpeg: false, second_jpeg: false, raf: false, settled: false, name: Name(0), loss: None };

struct Entries(UnsafeCell<[Entry; PICTURES]>);
// SAFETY: every access holds the critical pair.
unsafe impl Sync for Entries {}
static ENTRIES: Entries = Entries(UnsafeCell::new([EMPTY; PICTURES]));

/// The entry of `picture`, new when another picture had its place. The critical pair is held.
unsafe fn with_entry(picture: u32, use_entry: impl FnOnce(&mut Entry)) {
    let serial = unsafe { picture_record(picture).offset(SERIAL).word() };
    if let Some(entry) = unsafe { &mut *ENTRIES.0.get() }.get_mut(picture as usize) {
        if entry.serial != serial {
            *entry = Entry { serial, ..EMPTY };
        }
        use_entry(entry);
    }
}

/// From the save's own task, when `file` is closed.
pub(crate) unsafe fn file_saved(picture: u32, file: SavedFile) {
    let mut path = [0; 25];
    for (at, byte) in (0..).zip(&mut path) {
        *byte = unsafe { SAVED_PATH.offset(ByteOffset(at)).byte() };
    }
    let name = Name::of(&path);
    with_critical(|| unsafe {
        with_entry(picture, |entry| {
            entry.name = name;
            match file {
                SavedFile::Jpeg => entry.jpeg = true,
                SavedFile::SecondJpeg => entry.second_jpeg = true,
                SavedFile::Raf => entry.raf = true,
            }
        });
    });
}

pub(crate) unsafe fn save_failed(picture: u32, status: i32) {
    let from_card = Loss::from_card_writer(unsafe { CARD_LOSS.word() });
    let loss = if status == SAVE_NEEDS_CHECK { Loss::CardNeedsCheck } else { from_card.unwrap_or(Loss::Other) };
    with_critical(|| unsafe { with_entry(picture, |entry| entry.loss = Some(loss)) });
}

#[unsafe(no_mangle)]
unsafe extern "C" fn xm1_develop_failed_in(picture: u32) {
    let loss = if any_device_lost() { Loss::DeviceSilent } else { Loss::Development };
    with_critical(|| unsafe { with_entry(picture, |entry| entry.loss = entry.loss.or(Some(loss))) });
}

/// Once for each picture, from the module's task.
#[unsafe(no_mangle)]
unsafe extern "C" fn xm1_develop_settle_picture(picture: u32) {
    let due_of = |condition| unsafe { holds_condition(picture, condition) };
    let (jpeg, second, raf) = (due_of(DUE_JPEG), due_of(DUE_SECOND_JPEG), due_of(DUE_RAF));
    with_critical(|| unsafe {
        with_entry(picture, |entry| {
            if core::mem::replace(&mut entry.settled, true) {
                return;
            }
            let due = Files::NONE.with_if(jpeg || second, Files::JPEG).with_if(raf, Files::RAF);
            let jpegs = (jpeg || second) && (entry.jpeg || !jpeg) && (entry.second_jpeg || !second);
            let saved = Files::NONE.with_if(jpegs, Files::JPEG).with_if(raf && entry.raf, Files::RAF);
            let [last, name, loss, losses] = &xm1_develop_picture_report;
            let before = Report { last: last.load(Relaxed), name: Name(name.load(Relaxed)), loss: loss.load(Relaxed), losses: losses.load(Relaxed) };
            let cause = entry.loss.unwrap_or(if any_device_lost() { Loss::DeviceSilent } else { Loss::Other });
            let after = before.after(due, saved, entry.name, cause);
            let line = &xm1_develop_picture_lines[(after.ended().wrapping_sub(1) % 8) as usize];
            line.serial.store(entry.serial, Relaxed);
            line.files.store(if after.losses == before.losses { after.last & 0xf } else { after.loss }, Relaxed);
            line.name.store(entry.name.0, Relaxed);
            name.store(after.name.0, Relaxed);
            loss.store(after.loss, Relaxed);
            losses.store(after.losses, Release);
            last.store(after.last, Release);
        });
    });
}

/// In place of `0xe77888`.
#[unsafe(no_mangle)]
unsafe extern "C" fn xm1_develop_files_ended(picture: u32) {
    unsafe {
        xm1_develop_settle_picture(picture);
        xm1_develop_files_ended_stock(picture);
    }
}

/// How many more pictures find a free raw frame and a free still buffer, as `0xe7a3ec` asks before it lets an exposure begin.
#[unsafe(no_mangle)]
unsafe extern "C" fn xm1_develop_picture_room() -> u32 {
    unsafe { xm1_pipeline_objects_free(RAW_FRAMES).min(xm1_pipeline_objects_free(STILL_WORK)) }
}
