//! The file service's calls on a clip that is still being written.

use super::*;
use crate::filesystem_catalog::CLIPS;

/// After the open of `picture`.
pub(super) fn begin(writer: &mut PictureWriter, card: &mut CameraCard, picture: Picture<'_>) -> Result<(), SaveError> {
    if CLIPS && picture.is_clip() { writer.begin_clip(card) } else { Ok(()) }
}

/// Whether the open file is a clip that stays on the card without a close.
pub(super) fn is_named(writer: &PictureWriter) -> bool { CLIPS && writer.is_named() }

pub(super) fn write(writer: &mut PictureWriter, card: &mut CameraCard, bytes: &[u8]) -> Result<(), Raw> {
    if !CLIPS || !writer.is_clip() {
        return Ok(writer.write(card, bytes)?);
    }
    // A clip in many pieces changes the tables here.
    // SAFETY: Task 28, with no stock write open.
    unsafe { write_caches() }?;
    let written = writer.write_next(card, bytes);
    settle(Volume(0), writer);
    Ok(written?)
}

/// The next write goes to the end.
pub(super) fn forget_place() {
    if CLIPS {
        // SAFETY: Task 28.
        let _ = unsafe { (*addr_of_mut!(WRITER)).seek(None) };
    }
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
        (2, 0, 0) => commit(writer, &mut card, now()),
        (0, _, 0) => writer.seek(Some(low)).map_or(Raw::BadSeek, |()| Raw::Done),
        _ => {
            forget_place();
            Raw::BadSeek
        }
    })
}

#[inline(never)]
fn commit(writer: &mut PictureWriter, card: &mut CameraCard, stamp: Stamp) -> Raw {
    // SAFETY: Task 28, with no stock write open.
    let result = unsafe { write_caches() }.and_then(|()| Ok(writer.commit(card, stamp)?));
    settle(Volume(0), writer);
    // The name lies in no table.
    drop_caches();
    let raw = result.err().unwrap_or(Raw::Done);
    if writer.has_failed() && !writer.is_named() {
        current_lost(raw as u32);
    }
    raw
}

#[inline(never)]
fn close_clip(writer: &mut PictureWriter, card: &mut CameraCard, stamp: Stamp) -> Result<(), SaveError> {
    if !writer.is_named() {
        writer.commit(card, stamp)?;
    }
    writer.close_clip()
}

/// A clip that has its name stays as its last commit left it.
pub(super) fn close(writer: &mut PictureWriter, card: &mut CameraCard, limit: Option<u32>, stamp: Stamp) -> Result<(), SaveError> {
    if CLIPS && writer.is_clip() {
        return close_clip(writer, card, stamp);
    }
    if let Some(bytes) = limit {
        writer.cut(bytes)?;
    }
    writer.close(card, stamp)
}
