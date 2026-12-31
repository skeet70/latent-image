//! The whole record that a conversion starts with, in stock's layout.

use xm1_raw_file::{frame, taken::Taken, Saved, RECORD_BYTES};
use xm1_record_pool::RecordSlot;

use crate::{picture::Unknown, Changes};

pub const FRAME_BYTES: usize = 0x3280;

/// Where the conversion has its data. All are addresses as the development reads them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Places {
    /// The raw frame. The file's pixels start at `frame::LEAD_BYTES` in it.
    pub raw_frame: u32,
    /// Of the file's tag block, 57 bytes: see `Saved::coefficient_block`.
    pub coefficient_block: u32,
    pub workspace: u32,
    pub matching: u32,
}

pub(crate) const MODE: u32 = 11;
const PACKED: u32 = 0x10;
/// The coefficients' block lies this far behind the address that the record keeps.
const BLOCK_OFFSET: u32 = 0x14c;

pub(crate) fn set_slot(record: &mut [u8; FRAME_BYTES], slot: RecordSlot) {
    record[0x7c..0x80].copy_from_slice(&u32::from(slot.0).to_le_bytes());
}

/// All but the record's slot in the pool. `converted_at` is an Exif date. The old contents of `record` do not matter.
pub fn lay_out(record: &mut [u8; FRAME_BYTES], saved: &Saved, changes: &Changes, taken: &Taken, converted_at: &[u8; 20], places: &Places) -> Result<(), Unknown> {
    record.fill(0);
    let mut put = |at: usize, value: u32| record[at..at + 4].copy_from_slice(&value.to_le_bytes());
    // No task has a stage yet.
    for task in 0..16 {
        put(4 * task, 0x100);
    }
    put(0x78, MODE);
    put(0x3228, places.matching);
    put(0x3264, u32::MAX);
    put(0x3268, 1);
    put(0x3254, taken.largest_aperture.0);
    put(0x3258, taken.stabilized.into());

    let known: &mut [u8; RECORD_BYTES] = record.first_chunk_mut().unwrap();
    saved.restore(known);
    changes.apply(taken, known);
    known[0x1684..0x1698].copy_from_slice(converted_at);
    let mut put = |at: usize, value: u32| known[at..at + 4].copy_from_slice(&value.to_le_bytes());
    put(0x1884, places.coefficient_block.wrapping_sub(BLOCK_OFFSET));
    put(0x19a8, taken.rating);
    put(0x19b0, 0);
    put(0x220c, places.workspace);
    put(0x604, 1);
    put(0x4ac, 0);

    let word = |at: usize| u32::from_le_bytes(known[at..at + 4].try_into().unwrap());
    let (lines, pixels, flags) = (word(0x428), word(0x42c), word(0x49c));
    if flags & PACKED == 0 {
        return Err(Unknown(0x49c));
    }
    // The development halts on these, stock's as well as ours.
    let position = word(0x4b4);
    if position == 0x19 || (position == 1 && word(0x710) & 0x400 != 0) {
        return Err(Unknown(0x4b4));
    }
    if lines > frame::LINES || pixels > frame::WIDTH {
        return Err(Unknown(0x428));
    }
    for (at, value) in [
        (0x8c, places.raw_frame.wrapping_add(frame::LEAD_BYTES)), (0x90, lines * frame::LINE_BYTES), (0x94, frame::LINE_BYTES),
        (0x98, pixels * 3 / 2), (0x9c, lines), (0xa0, flags),
    ] {
        record[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    Ok(())
}
