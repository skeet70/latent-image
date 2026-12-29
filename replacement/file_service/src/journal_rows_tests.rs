use std::collections::HashMap;

use crate::journal_rows::copy_rows;
use xm1_trace_wire::journal_rows::{EXCEPTION_CLASS, FIRST_ROW, ROW_BYTES, TABLE_END, VFP_OWNER_A, WINDOWS};

/// `task_progress` through the uncached alias.
const TASKS: u32 = 0x40b2_0200;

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
    let (words, skipped) = copied(&[(TASKS, 8), (0x40b18000, 4), (0x40b1e058, 4), (VFP_OWNER_A, 4), (EXCEPTION_CLASS[1], 4)], 32);
    assert_eq!(skipped, 0);
    assert_eq!(words, [TASKS, TASKS + 4, 0x40b18000, 0x40b1e058, VFP_OWNER_A, EXCEPTION_CLASS[1], 0, 0]);
}

#[test]
fn a_row_outside_every_window_is_skipped_counted_and_keeps_its_place() {
    let (words, skipped) = copied(&[(0xae0000, 4), (TASKS, 4)], 12);
    assert_eq!(skipped, 1);
    assert_eq!(words, [0, TASKS, 0]);
}

#[test]
fn a_page_row_at_its_cached_address_is_skipped() {
    let (words, skipped) = copied(&[(TASKS & !0x4000_0000, 4), (TASKS, 4)], 8);
    assert_eq!(skipped, 1);
    assert_eq!(words, [0, TASKS]);
}

#[test]
fn a_single_word_window_admits_that_word_alone() {
    let (words, skipped) = copied(&[(VFP_OWNER_A, 8), (EXCEPTION_CLASS[0] - 4, 4), (0x000d_da98, 4), (EXCEPTION_CLASS[0], 4)], 20);
    assert_eq!(skipped, 3);
    assert_eq!(words, [0, 0, 0, 0, EXCEPTION_CLASS[0]]);
}

#[test]
fn a_row_crossing_a_window_end_is_skipped() {
    let [_, high] = WINDOWS[0];
    let (words, skipped) = copied(&[(high - 4, 8), (TASKS, 4)], 12);
    assert_eq!(skipped, 1);
    assert_eq!(words, [0, 0, TASKS]);
}

#[test]
fn an_unaligned_row_is_skipped() {
    let (words, skipped) = copied(&[(TASKS + 2, 4), (TASKS, 6)], 12);
    assert_eq!(skipped, 2);
    assert_eq!(words, [0, 0, 0]);
}

#[test]
fn a_row_whose_end_wraps_is_skipped() {
    let (words, skipped) = copied(&[(TASKS, 0xffff_fffc)], 8);
    assert_eq!(skipped, 1);
    assert_eq!(words, [0, 0]);
}

#[test]
fn a_row_past_the_space_is_skipped_and_ends_the_walk() {
    let (words, skipped) = copied(&[(TASKS, 4), (TASKS, 8), (TASKS + 4, 4)], 8);
    assert_eq!(skipped, 1);
    assert_eq!(words, [TASKS, 0]);
}

#[test]
fn the_walk_reads_no_row_past_the_table_end() {
    let rows = vec![(TASKS, 0); ((TABLE_END - FIRST_ROW) / ROW_BYTES) as usize];
    let mut words = memory(&rows);
    let past = FIRST_ROW + ROW_BYTES * rows.len() as u32;
    words.insert(past, TASKS);
    words.insert(past + 4, 4);
    let mut out = vec![0u8; 4];
    let skipped = copy_rows(&mut out, &WINDOWS, |at| words.get(&at).copied().unwrap_or(0));
    assert_eq!((skipped, out), (0, vec![0; 4]));
}
