//! K7b: loader A's S3d services and tick callbacks count into `xm1_trace_wire::lifecycle_progress`. Each call that
//! takes the scheduler lock calls `note` once, with the lock held and IRQ masked.

use core::ptr::{read_volatile, write_volatile};

use crate::s3d::layout::{Domain, Task};
use crate::s3d::{Entry, Outcome};
use xm1_trace_wire::lifecycle_progress as page;

const _: () = assert!(Outcome::DelayElapsed as usize + 1 == page::OUTCOMES.len());
const _: () = assert!(Entry::DelayCallback as usize + 1 == page::ENTRIES.len());

const PAGE: u32 = page::ALIAS | page::BASE;

#[inline(always)]
fn read(offset: u32) -> u32 {
    unsafe { read_volatile((PAGE + offset) as *const u32) }
}

#[inline(always)]
fn write(offset: u32, value: u32) {
    unsafe { write_volatile((PAGE + offset) as *mut u32, value) }
}

#[inline(always)]
fn bump(offset: u32) {
    write(offset, read(offset).wrapping_add(1));
}

#[inline(always)]
fn word(at: u32) -> u32 {
    unsafe { read_volatile(at as *const u32) }
}

const TASKS: u32 = Domain::A.words().task_table.0;
const fn record(slot: u32) -> u32 {
    TASKS + (slot - 1) * Task::SIZE
}

const GATE_RECORDS: [u32; 6] = {
    let g = page::GATE_TASKS;
    [record(g[0]), record(g[1]), record(g[2]), record(g[3]), record(g[4]), record(g[5])]
};

/// A delay callback this many ticks after its expiry or later is late: the tick period.
const LATE_TICKS: i32 = 10;

// A `note` code: the entry index in bits 0..4, the outcome index in bits 4..9, the entry code in bits 16..28.
const OUTCOME_SHIFT: u32 = 4;
const CODE_SHIFT: u32 = 16;

#[inline(always)]
pub(crate) fn note(entry: Entry, outcome: Outcome, task: Task, value: u32) {
    let code = entry as u32 | (outcome as u32) << OUTCOME_SHIFT | page::ENTRIES[entry as usize] << CODE_SHIFT;
    xm1_k7b_note(code, task.0 .0, value)
}

#[no_mangle]
#[inline(never)]
#[link_section = ".text.k7b_note"]
pub extern "C" fn xm1_k7b_note(code: u32, task: u32, value: u32) {
    let entry = code & 0xf;
    let outcome = (code >> OUTCOME_SHIFT) & 0x1f;
    let op = code >> CODE_SHIFT | outcome << 16;
    bump(page::CALLS + 4 * entry);
    bump(page::OUTCOME_COUNTS + 4 * outcome);
    if outcome == Outcome::Terminated as u32 || outcome == Outcome::Released as u32 || outcome == Outcome::PriorityLost as u32 {
        write(page::LAST_TARGET, task);
        write(page::LAST_OP, op);
    }
    let mut index = 0;
    while index < GATE_RECORDS.len() {
        let row = page::GATE + page::GATE_ROW_BYTES * index as u32;
        if GATE_RECORDS[index] == task {
            let tick = word(Domain::A.words().tick_now.0);
            write(row, op);
            write(row + 4, word(task + 0x0c));
            write(row + 8, tick);
            if entry == Entry::DelayCallback as u32 {
                if tick.wrapping_sub(read(row + 12)) as i32 >= LATE_TICKS {
                    bump(page::DELAY_LATE);
                }
            } else {
                write(row + 12, value);
            }
            return;
        }
        index += 1;
    }
}

/// The lost-boost control's caller, Task 34, and how many of its boosts take effect before the one it drops.
#[cfg(feature = "lost-boost-control")]
const BOOSTER: u32 = record(34);
#[cfg(feature = "lost-boost-control")]
const LOST_BOOST_AT: u32 = 50;

/// Whether this priority change, made by the running task, is Task 34's `LOST_BOOST_AT`-th boost: a new priority
/// more urgent than the target's current one. Counts each boost in `CONTROL`.
#[cfg(feature = "lost-boost-control")]
#[inline(always)]
pub(crate) fn lose_boost(task: Task, priority: u8) -> bool {
    if word(Domain::A.words().running.0) != BOOSTER
        || priority >= unsafe { read_volatile(task.priority().0 as *const u8) }
    {
        return false;
    }
    let count = read(page::CONTROL).wrapping_add(1);
    write(page::CONTROL, count);
    count == LOST_BOOST_AT
}
