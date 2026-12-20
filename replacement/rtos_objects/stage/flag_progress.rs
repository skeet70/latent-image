//! K4 counters in `xm1_trace_wire::flag_progress`. Updates run under the object domain's object lock.

use core::ptr::{read_volatile, write_volatile};
use xm1_trace_wire::flag_progress as page;

/// The object domain's block: 0 for A, 1 for B.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
pub struct Block(pub u32);

pub const A: Block = Block(0);

#[inline(always)]
fn word(offset: u32) -> *mut u32 {
    (page::ALIAS | (page::BASE + offset)) as *mut u32
}

#[inline(always)]
fn summary(block: Block, offset: u32) -> *mut u32 {
    word(page::SUMMARY + block.0 * page::SUMMARY_BYTES + offset)
}

/// Row word `index` of flag `slot`.
#[inline(always)]
fn row(block: Block, slot: u32, index: u32) -> *mut u32 {
    word(page::ROWS + (block.0 * page::FLAG_COUNT + slot - 1) * page::ROW_BYTES + 4 * index)
}

/// Domain A flag `slot`'s named row, when it has one.
#[inline(always)]
fn named(block: Block, slot: u32) -> Option<u32> {
    if block != A {
        return None;
    }
    let mut index = 0;
    while index < page::NAMED_FLAGS.len() {
        if page::NAMED_FLAGS[index] == slot {
            return Some(page::NAMED + index as u32 * page::NAMED_ROW_BYTES);
        }
        index += 1;
    }
    None
}

/// Adds one to the saturating field `mask << shift` at `at`.
#[inline(always)]
fn bump(at: *mut u32, shift: u32, mask: u32) {
    unsafe {
        let value = read_volatile(at);
        if (value >> shift) & mask != mask {
            write_volatile(at, value + (1 << shift));
        }
    }
}

/// Adds one to the saturating low half of the tally at `offset`, recording `slot` as its last flag.
#[inline(always)]
pub fn tally(block: Block, offset: u32, slot: u32) {
    unsafe {
        let at = summary(block, offset);
        let total = read_volatile(at) & 0xffff;
        write_volatile(at, (total + (total != 0xffff) as u32) | slot << 16);
    }
}

/// Adds one to the saturating high half of the summary word at `offset` when `high`, else to its low half.
#[inline(always)]
pub fn halves(block: Block, offset: u32, high: bool) {
    bump(summary(block, offset), if high { 16 } else { 0 }, 0xffff);
}

/// Adds one to the saturating field `mask << shift` of flag `slot`'s row word `index`, and to its named copy.
#[inline(always)]
pub fn count(block: Block, slot: u32, index: u32, shift: u32, mask: u32) {
    let at = row(block, slot, index);
    bump(at, shift, mask);
    if let Some(offset) = named(block, slot) {
        unsafe { write_volatile(word(offset + 8 + 4 * index), read_volatile(at)) };
    }
}

/// Records flag `slot`'s pattern after an owned operation and the wanted mask of the waiter it left blocked.
#[inline(always)]
pub fn state(block: Block, slot: u32, pattern: u32, wanted: Option<u32>) {
    if let Some(offset) = named(block, slot) {
        unsafe {
            write_volatile(word(offset), pattern);
            if let Some(wanted) = wanted {
                write_volatile(word(offset + 4), wanted);
            }
        }
    }
}

#[inline(always)]
pub fn last_timeout(block: Block, task: u32, slot: u32) {
    unsafe { write_volatile(summary(block, page::LAST_TIMEOUT), task | slot << 16) };
}

/// Counts one operation a control variant examined and returns the count before it.
#[cfg(any(feature = "spurious-timeout-control", feature = "lost-set-control"))]
#[inline(always)]
pub fn control(block: Block) -> u32 {
    let at = summary(block, page::CONTROL);
    unsafe {
        let before = read_volatile(at);
        write_volatile(at, before.wrapping_add(1));
        before
    }
}
