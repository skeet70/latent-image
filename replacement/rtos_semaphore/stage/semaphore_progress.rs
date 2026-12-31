//! K3 counters in `xm1_trace_wire::semaphore_progress`. Domain-block updates run under the object domain's
//! object lock.

use core::ptr::{read_volatile, write_volatile};
use xm1_trace_wire::semaphore_progress as page;

/// The object domain's block: 0 for A, 1 for B.
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct Page(pub u32);

#[inline(always)]
fn at(block: Page, offset: u32) -> *mut u32 {
    (page::ALIAS | (page::BASE + page::DOMAIN + block.0 * page::DOMAIN_BYTES + offset)) as *mut u32
}

/// Adds one to the saturating low half of the tally at `offset`, recording `slot` as its last semaphore.
#[inline(always)]
pub fn tally(block: Page, offset: u32, slot: u32) {
    unsafe {
        let word = at(block, offset);
        let total = read_volatile(word) & 0xffff;
        write_volatile(word, (total + (total != 0xffff) as u32) | slot << 16);
    }
}

/// Adds one to the saturating field `mask << shift` of semaphore `slot`'s row, then to the tally at `offset`.
#[inline(always)]
pub fn count(block: Page, slot: u32, shift: u32, mask: u32, offset: u32) {
    unsafe {
        let word = at(block, page::ROWS + 4 * (slot - 1));
        let value = read_volatile(word);
        if (value >> shift) & mask != mask {
            write_volatile(word, value + (1 << shift));
        }
    }
    tally(block, offset, slot);
}

/// Adds one to the saturating half of `page::WAKES`: the high half for a handler signal.
#[inline(always)]
pub fn wake(block: Page, handler: bool) {
    let shift = if handler { 16 } else { 0 };
    unsafe {
        let word = at(block, page::WAKES);
        let value = read_volatile(word);
        if (value >> shift) & 0xffff != 0xffff {
            write_volatile(word, value + (1 << shift));
        }
    }
}

/// Raises `page::DEEPEST` to a waiter queue of `length` on semaphore `slot`.
#[inline(always)]
pub fn deepest(block: Page, slot: u32, length: u32) {
    unsafe {
        let word = at(block, page::DEEPEST);
        if length > read_volatile(word) & 0xffff {
            write_volatile(word, length | slot << 16);
        }
    }
}

#[inline(always)]
pub fn last_timeout(block: Page, task: u32, slot: u32) {
    unsafe { write_volatile(at(block, page::LAST_TIMEOUT), task | slot << 16) };
}

/// Records semaphore `slot` as the last one entry-domain task slot `task` waited on or polled.
#[inline(always)]
pub fn waited(task: u32, slot: u32) {
    if task.wrapping_sub(1) < page::TASK_SLOTS {
        let byte = (page::ALIAS | (page::BASE + page::LAST_WAITED + task - 1)) as *mut u8;
        unsafe { write_volatile(byte, slot as u8) };
    }
}

/// Counts one operation a control variant examined and returns the count before it.
#[cfg(any(feature = "signal-loss-control", feature = "bus-lock-timeout-control"))]
#[inline(always)]
pub fn control(block: Page) -> u32 {
    let word = at(block, page::CONTROL);
    unsafe {
        let before = read_volatile(word);
        write_volatile(word, before.wrapping_add(1));
        before
    }
}

/// Sets the control count to 1 when it is 0; true when it did.
#[cfg(feature = "handler-signal-control")]
#[inline(always)]
pub fn control_first(block: Page) -> bool {
    let word = at(block, page::CONTROL);
    unsafe {
        let first = read_volatile(word) == 0;
        if first {
            write_volatile(word, 1);
        }
        first
    }
}
