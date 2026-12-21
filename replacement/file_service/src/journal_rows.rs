//! The startup journal's row copier over `xm1_trace_wire::journal_rows`.

use xm1_trace_wire::journal_rows::{FIRST_ROW, ROW_BYTES, TABLE_END};

/// Copies the table's rows into `out` in order, `read` giving the word at a physical address, and returns the rows
/// skipped. A row outside `windows` or not word-aligned keeps its bytes 0; a row longer than the rest of `out` ends
/// the walk.
#[inline(never)]
pub fn copy_rows(out: &mut [u8], windows: &[[u32; 2]], read: impl Fn(u32) -> u32) -> u32 {
    let mut skipped = 0;
    let mut rest = out;
    let mut row = FIRST_ROW;
    while row <= TABLE_END - ROW_BYTES {
        let (address, length) = (read(row), read(row + 4));
        if address == 0 {
            break;
        }
        row += ROW_BYTES;
        if length as usize > rest.len() {
            skipped += 1;
            break;
        }
        let (into, tail) = core::mem::take(&mut rest).split_at_mut(length as usize);
        rest = tail;
        let end = address.wrapping_add(length);
        if (address | length) & 3 == 0 && windows.iter().any(|&[low, high]| low <= address && address <= end && end <= high) {
            let mut source = address;
            for chunk in into.chunks_exact_mut(4) {
                chunk.copy_from_slice(&read(source).to_le_bytes());
                source += 4;
            }
        } else {
            skipped += 1;
        }
    }
    skipped
}
