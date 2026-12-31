//! The file service's calls on a clip that is still being written.

use super::*;
use crate::filesystem_card::CARD_SECTOR_BYTES;
use crate::filesystem_catalog::CLIPS;

/// Where the next write goes, in bytes from the start of the clip, or [`AT_END`].
#[link_section = ".state.clip_place"]
static mut PLACE: u32 = AT_END;
const AT_END: u32 = u32::MAX;

/// After the open of `picture`.
pub(super) fn begin(writer: &mut PictureWriter, card: &mut CameraCard, picture: Picture<'_>) -> Result<(), SaveError> {
    if !CLIPS || !picture.is_clip() {
        return Ok(());
    }
    // SAFETY: Task 28.
    unsafe { write_volatile(addr_of_mut!(PLACE), AT_END) };
    writer.begin_clip(card)
}

/// Whether the open file is a clip that stays on the card without a close.
pub(super) fn is_named(writer: &PictureWriter) -> bool { CLIPS && writer.is_named() }

/// Appends, or writes in place once after a seek. In place: whole sectors, a single one with its read-back.
pub(super) fn write(writer: &mut PictureWriter, card: &mut CameraCard, bytes: &[u8]) -> Result<(), SaveError> {
    if !CLIPS || !writer.is_clip() {
        return writer.write(card, bytes);
    }
    // SAFETY: Task 28.
    let place = unsafe { core::ptr::replace(addr_of_mut!(PLACE), AT_END) };
    let written = match (place, <&[u8; CARD_SECTOR_BYTES]>::try_from(bytes)) {
        (AT_END, _) => writer.write(card, bytes),
        (place, Ok(sector)) => writer.overwrite_sector(card, place, sector),
        (place, Err(_)) => writer.overwrite(card, place, bytes),
    };
    settle(Volume(0), writer);
    written
}

/// From the start: the place of the next write alone. To the end: the file has its name and everything written so far.
/// `None` for a picture.
pub(super) fn seek(low: u32, high: u32, whence: u32) -> Option<Raw> {
    // SAFETY: Task 28.
    let (writer, mut card) = unsafe { parts(Volume(0)) };
    if !CLIPS || !writer.is_clip() {
        return None;
    }
    Some(match (whence, low, high) {
        (0, place, 0) if place as usize % CARD_SECTOR_BYTES == 0 && writer.size().is_some_and(|size| place < size) => {
            // SAFETY: Task 28.
            unsafe { write_volatile(addr_of_mut!(PLACE), place) };
            Raw::Done
        }
        (2, 0, 0) => commit(writer, &mut card, now()),
        _ => Raw::BadSeek,
    })
}

#[inline(never)]
fn commit(writer: &mut PictureWriter, card: &mut CameraCard, stamp: Stamp) -> Raw {
    // SAFETY: Task 28, with no stock write open.
    let result = unsafe { write_caches() }.and_then(|()| Ok(writer.commit(card, stamp)?));
    settle(Volume(0), writer);
    // The name lies in no table.
    drop_caches();
    match result {
        Ok(()) => Raw::Done,
        Err(raw) => {
            if !writer.is_named() {
                current_lost(raw as u32);
            }
            raw
        }
    }
}

/// A clip that has its name stays as its last commit left it.
pub(super) fn close(writer: &mut PictureWriter, card: &mut CameraCard, limit: Option<u32>, stamp: Stamp) -> Result<(), SaveError> {
    if CLIPS && writer.is_clip() {
        if !writer.is_named() {
            writer.commit(card, stamp)?;
        }
        return writer.close_clip();
    }
    if let Some(bytes) = limit {
        writer.cut(bytes)?;
    }
    writer.close(card, stamp)
}
