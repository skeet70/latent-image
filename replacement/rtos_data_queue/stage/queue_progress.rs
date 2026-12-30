//! K2 counters in `xm1_trace_wire::queue_progress`. Callers hold the object domain's object lock.

use core::ptr::{read_volatile, write_volatile};
use xm1_trace_wire::queue_progress as page;

/// The object domain's block: 0 for A, 1 for B.
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct Block(pub u32);

#[inline(always)]
fn at(block: Block, offset: u32) -> *mut u32 {
    (page::ALIAS | (page::BASE + page::DOMAIN + block.0 * page::DOMAIN_BYTES + offset)) as *mut u32
}

/// Raises the ring high water of channel `slot` to `count`, and the domain's highest-water channel with it.
#[inline(always)]
#[link_section = ".text.queue_progress_raise"]
pub fn raise(block: Block, slot: u32, count: u32) {
    let count = count.min(page::HIGH_WATER_MASK);
    unsafe {
        let word = at(block, page::CHANNELS + 4 * (slot - 1));
        let value = read_volatile(word);
        if count > value & page::HIGH_WATER_MASK {
            write_volatile(word, (value & !page::HIGH_WATER_MASK) | count);
            let highest = at(block, page::HIGHEST_WATER);
            if count > read_volatile(highest) >> 16 {
                write_volatile(highest, slot | count << 16);
            }
        }
    }
}

/// Adds one to the saturating field `mask << shift` of the word at `row` and to the tally at `tally`, recording
/// `id` as the tally's last id. True when the field was 0.
#[inline(always)]
#[link_section = ".text.queue_progress_count"]
pub fn count(block: Block, row: u32, shift: u32, mask: u32, tally: u32, id: u32) -> bool {
    unsafe {
        let word = at(block, row);
        let value = read_volatile(word);
        let field = (value >> shift) & mask;
        if field != mask {
            write_volatile(word, value + (1 << shift));
        }
        let sum = at(block, tally);
        let total = read_volatile(sum) & 0xffff;
        write_volatile(sum, (total + (total != 0xffff) as u32) | id << 16);
        field == 0
    }
}

/// Adds one to the tally word at bank address `at`, outside the domain blocks, recording `id` as its last id.
#[cfg(feature = "domain-b")]
#[inline(always)]
pub fn tally_at(at: u32, id: u32) {
    let word = (page::ALIAS | at) as *mut u32;
    unsafe {
        let total = read_volatile(word) & 0xffff;
        write_volatile(word, (total + (total != 0xffff) as u32) | id << 16);
    }
}

/// Appends channel `slot` to the domain's first four dropping channels.
#[inline(always)]
#[link_section = ".text.queue_progress_count"]
pub fn first_drop(block: Block, slot: u32) {
    unsafe {
        let word = at(block, page::DROPPING);
        let value = read_volatile(word);
        if value >> 24 == 0 {
            let shift = (32 - value.leading_zeros() + 7) / 8 * 8;
            write_volatile(word, value | slot << shift);
        }
    }
}

/// Counts one gate-object operation of a control variant and returns the count before it.
#[cfg(any(feature = "queue-full-control", feature = "pool-refusal-control"))]
#[inline(always)]
pub fn control(block: Block) -> u32 {
    let word = at(block, page::CONTROL);
    unsafe {
        let before = read_volatile(word);
        write_volatile(word, before.wrapping_add(1));
        before
    }
}
