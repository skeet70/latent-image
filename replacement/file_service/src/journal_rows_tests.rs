use std::collections::HashMap;

use crate::journal_rows::copy_rows;
use xm1_trace_wire::journal_rows::{FIRST_ROW, ROW_BYTES, TABLE_END, WINDOWS};

fn memory(rows: &[(u32, u32)]) -> HashMap<u32, u32> {
    let mut words = HashMap::new();
    for [low, high] in WINDOWS {
        for at in (low..high).step_by(4) {
            words.insert(at, at);
        }
    }
    for at in (0xae0000..0xae0100).step_by(4) {
        words.insert(at, 0xe7f000f0);
    }
    for (index, &(address, length)) in rows.iter().enumerate() {
        let row = FIRST_ROW + ROW_BYTES * index as u32;
        words.insert(row, address);
        words.insert(row + 4, length);
    }
    words.insert(FIRST_ROW + ROW_BYTES * rows.len() as u32, 0);
    words
}

fn copied(rows: &[(u32, u32)], space: usize) -> (Vec<u32>, u32) {
    let words = memory(rows);
    let mut out = vec![0u8; space];
    let skipped = copy_rows(&mut out, &WINDOWS, |at| words.get(&at).copied().unwrap_or(0xdead_beef));
    (out.chunks_exact(4).map(|chunk| u32::from_le_bytes(chunk.try_into().unwrap())).collect(), skipped)
}

#[test]
fn rows_inside_windows_copy_in_table_order() {
    let (words, skipped) = copied(&[(0xb20200, 8), (0xb18000, 4), (0xb1e058, 4)], 32);
    assert_eq!(skipped, 0);
    assert_eq!(words, [0xb20200, 0xb20204, 0xb18000, 0xb1e058, 0, 0, 0, 0]);
}

#[test]
fn a_row_outside_every_window_is_skipped_counted_and_keeps_its_place() {
    let (words, skipped) = copied(&[(0xae0000, 4), (0xb20200, 4)], 12);
    assert_eq!(skipped, 1);
    assert_eq!(words, [0, 0xb20200, 0]);
}

#[test]
fn a_row_crossing_a_window_end_is_skipped() {
    let [_, high] = WINDOWS[0];
    let (words, skipped) = copied(&[(high - 4, 8), (0xb20200, 4)], 12);
    assert_eq!(skipped, 1);
    assert_eq!(words, [0, 0, 0xb20200]);
}

#[test]
fn an_unaligned_row_is_skipped() {
    let (words, skipped) = copied(&[(0xb20202, 4), (0xb20200, 6)], 12);
    assert_eq!(skipped, 2);
    assert_eq!(words, [0, 0, 0]);
}

#[test]
fn a_row_whose_end_wraps_is_skipped() {
    let (words, skipped) = copied(&[(0xb20200, 0xffff_fffc)], 8);
    assert_eq!(skipped, 1);
    assert_eq!(words, [0, 0]);
}

#[test]
fn a_row_past_the_space_is_skipped_and_ends_the_walk() {
    let (words, skipped) = copied(&[(0xb20200, 4), (0xb20200, 8), (0xb20204, 4)], 8);
    assert_eq!(skipped, 1);
    assert_eq!(words, [0xb20200, 0]);
}

#[test]
fn the_walk_reads_no_row_past_the_table_end() {
    let rows = vec![(0xb20200, 0); ((TABLE_END - FIRST_ROW) / ROW_BYTES) as usize];
    let mut words = memory(&rows);
    let past = FIRST_ROW + ROW_BYTES * rows.len() as u32;
    words.insert(past, 0xb20200);
    words.insert(past + 4, 4);
    let mut out = vec![0u8; 4];
    let skipped = copy_rows(&mut out, &WINDOWS, |at| words.get(&at).copied().unwrap_or(0));
    assert_eq!((skipped, out), (0, vec![0; 4]));
}
