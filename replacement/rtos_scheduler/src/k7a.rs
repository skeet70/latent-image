//! K7a: the entry domain's S3a, S3b and S3c services count into its `xm1_trace_wire::task_progress` page. Each service
//! calls `note` once with interrupts masked and the scheduler lock held, and a blocked sleep once more after it resumes.
//! A note increments one counter and makes at most one last-operation store: `PEER_LAST`, or domain A's gate-task row
//! word, or domain B's last note.

use core::ptr::{read_volatile, write_volatile};

use xm1_trace_wire::task_progress as page;
pub(crate) use xm1_trace_wire::task_progress::{
    OUTCOME_BLOCKED, OUTCOME_CONSUMED, OUTCOME_DONE, OUTCOME_QUEUED, OUTCOME_READIED, OUTCOME_REFUSED, OUTCOME_RELEASED,
    OUTCOME_RESUMED,
};

use crate::{DomainId, DOMAIN};
#[cfg(feature = "domain-b")]
use xm1_trace_wire::domain_b_progress;

/// The domain whose tasks a service of this one counts as `PEER_CALLS`.
pub(crate) const PEER_DOMAIN: DomainId = match DOMAIN {
    crate::Domain::A => DomainId::B,
    crate::Domain::B => DomainId::A,
};

xm1_witness_panic::panic_handler!(xm1_witness_panic::Unit::K7aTasks);

/// The page's counter words from `READIED` up, by index.
const fn counter(word: u32) -> u32 {
    (word - page::READIED) / 4
}
const NO_COUNTER: u32 = 15;

// A `note` op: the slot offset in bits 0..12, the `CALLS` index in bits 12..16, the outcome in bits 16..19, and a flag
// for counter n in bit 16 + n. Bits 0..19 are the `GATE` row word.
const CALLS_SHIFT: u32 = 12;
const OUTCOME_SHIFT: u32 = 16;
const FLAG_SHIFT: u32 = 16;
const GATE_WORD: u32 = (1 << 19) - 1;
pub(crate) const DISPATCH: u32 = 1 << (FLAG_SHIFT + counter(page::DISPATCH_REQUESTS));
pub(crate) const CHANGED: u32 = 1 << (FLAG_SHIFT + counter(page::ROTATIONS));
pub(crate) const NESTED: u32 = 1 << (FLAG_SHIFT + counter(page::NESTED_DISABLES));
pub(crate) const PEER: u32 = 1 << (FLAG_SHIFT + counter(page::PEER_CALLS));
const FLAGS: u32 = DISPATCH | CHANGED | NESTED | PEER;
const _: () = assert!(FLAGS >> FLAG_SHIFT < 1 << counter(page::PEER_LAST) && FLAGS & GATE_WORD == 0);

/// The counter each outcome adds to, one nibble per outcome from `OUTCOME_DONE`.
const OUTCOME_COUNTERS: u32 = NO_COUNTER
    | counter(page::READIED) << (4 * OUTCOME_READIED)
    | counter(page::QUEUED) << (4 * OUTCOME_QUEUED)
    | counter(page::CONSUMED) << (4 * OUTCOME_CONSUMED)
    | counter(page::BLOCKED) << (4 * OUTCOME_BLOCKED)
    | counter(page::WAKE_REFUSALS) << (4 * OUTCOME_REFUSED)
    | counter(page::RESUMED) << (4 * OUTCOME_RESUMED)
    | counter(page::RELEASED) << (4 * OUTCOME_RELEASED);
const _: () = assert!(OUTCOME_DONE == 0 && OUTCOME_RESUMED == 6 && OUTCOME_RELEASED == 7);

/// The `CALLS` index of `slot`: its `ENTRIES` position, or the shared word after them.
#[inline(always)]
const fn calls(slot: u32) -> u32 {
    match slot {
        0x14 => 0,
        0x11c => 1,
        0x140 => 2,
        0x144 => 3,
        0x0c => 4,
        0x2c => 5,
        0x30 => 6,
        0x20 => 7,
        0x24 => 8,
        _ => 9,
    }
}
const _: () = {
    let mut index = 0;
    while index < page::ENTRIES.len() {
        assert!(calls(page::ENTRIES[index]) == index as u32);
        index += 1;
    }
};

/// The op of one service call at `slot` with `outcome`.
#[inline(always)]
pub(crate) const fn op(slot: u32, outcome: u32) -> u32 {
    slot | calls(slot) << CALLS_SHIFT | outcome << OUTCOME_SHIFT
}

/// Counts `op` and, when `task` is a gate task's record, records it in that task's row; `task` 0 is the running task.
/// The `no-telemetry` build calls neither routine.
#[inline(always)]
pub(crate) fn note(task: u32, op: u32) {
    #[cfg(not(feature = "no-telemetry"))]
    xm1_k7a_note(task, op);
    #[cfg(feature = "no-telemetry")]
    let _ = (task, op);
}

#[cfg(feature = "domain-a")]
const PAGE: u32 = page::ALIAS | page::BASE;
#[cfg(feature = "domain-b")]
const PAGE: u32 = page::ALIAS | domain_b_progress::TASK;

#[inline(always)]
fn read(offset: u32) -> u32 {
    unsafe { read_volatile((PAGE + offset) as *const u32) }
}

#[inline(always)]
fn write(offset: u32, value: u32) {
    unsafe { write_volatile((PAGE + offset) as *mut u32, value) }
}

#[cfg(feature = "domain-a")]
const TASKS: u32 = DOMAIN.words().task_table.0;
#[cfg(feature = "domain-a")]
const TASK_BYTES: u32 = crate::Task::SIZE;
/// The inverse of 7 modulo 2^32: a multiple of 7 times it is the quotient, any other value is at least 2^32 / 7.
#[cfg(feature = "domain-a")]
const SEVENTH: u32 = 0xb6db_6db7;
#[cfg(feature = "domain-a")]
const _: () = assert!(TASK_BYTES == 7 * 8 && SEVENTH.wrapping_mul(7) == 1);
/// `GATE_TASKS` less one, a byte each, the first four in the low word.
#[cfg(feature = "domain-a")]
const GATE_INDICES: (u32, u32) = {
    let g = page::GATE_TASKS;
    ((g[0] - 1) | (g[1] - 1) << 8 | (g[2] - 1) << 16 | (g[3] - 1) << 24, (g[4] - 1) | (g[5] - 1) << 8 | (g[6] - 1) << 16)
};

/// Bit `i % 32` of word `i / 32` is set for each gate task's index `i` (task id less one).
#[cfg(feature = "domain-a")]
const GATE_BITS: [u32; 3] = {
    let mut bits = [0; 3];
    let mut k = 0;
    while k < page::GATE_TASKS.len() {
        let index = page::GATE_TASKS[k] - 1;
        bits[(index / 32) as usize] |= 1 << (index % 32);
        k += 1;
    }
    bits
};

#[inline(always)]
fn bump(offset: u32) {
    write(offset, read(offset).wrapping_add(1));
}

#[cfg(feature = "no-telemetry")]
#[no_mangle]
#[link_section = ".text.k7a_note"]
pub extern "C" fn xm1_k7a_note(_task: u32, _op: u32) {}

#[cfg(all(feature = "no-telemetry", feature = "domain-a"))]
#[no_mangle]
#[link_section = ".text.k7a_gate"]
pub extern "C" fn xm1_k7a_gate(_task: u32, _op: u32) {}

#[cfg(not(feature = "no-telemetry"))]
#[no_mangle]
#[inline(never)]
#[link_section = ".text.k7a_note"]
pub extern "C" fn xm1_k7a_note(task: u32, op: u32) {
    if op & PEER != 0 {
        bump(page::PEER_CALLS);
        write(page::PEER_LAST, op & 0xfff);
        #[cfg(feature = "domain-b")]
        note_last(page::PEER_CALLS, task, op);
        return;
    }
    let counter = if op & DISPATCH != 0 {
        page::DISPATCH_REQUESTS
    } else if op & CHANGED != 0 {
        page::ROTATIONS
    } else if op & NESTED != 0 {
        page::NESTED_DISABLES
    } else {
        let outcome_counter = (OUTCOME_COUNTERS >> (4 * ((op >> OUTCOME_SHIFT) & 7))) & 0xf;
        if outcome_counter != NO_COUNTER {
            page::READIED + 4 * outcome_counter
        } else {
            page::CALLS + 4 * ((op >> CALLS_SHIFT) & 0xf)
        }
    };
    bump(counter);
    #[cfg(feature = "domain-a")]
    xm1_k7a_gate(task, op);
    #[cfg(feature = "domain-b")]
    note_last(counter, task, op);
}

/// The running task's record when `task` is 0.
#[cfg(not(feature = "no-telemetry"))]
#[inline(always)]
fn named(task: u32) -> u32 {
    if task == 0 { unsafe { read_volatile(DOMAIN.words().running.0 as *const u32) } } else { task }
}

#[cfg(all(feature = "domain-b", not(feature = "no-telemetry")))]
#[inline(always)]
fn note_last(counter: u32, task: u32, op: u32) {
    write(
        page::GATE,
        counter / 4
            | domain_b_progress::last_task(named(task), domain_b_progress::LAST_TASK_SHIFT)
            | ((op >> OUTCOME_SHIFT) & 7) << domain_b_progress::LAST_OUTCOME_SHIFT,
    );
}

/// Records `op` in the `GATE` row of `task` (0: the running task) when it is a gate task's record.
#[cfg(all(feature = "domain-a", not(feature = "no-telemetry")))]
#[no_mangle]
#[inline(never)]
#[link_section = ".text.k7a_gate"]
pub extern "C" fn xm1_k7a_gate(task: u32, op: u32) {
    let offset = named(task).wrapping_sub(TASKS);
    let index = (offset >> 3).wrapping_mul(SEVENTH);
    let bits = if index < 32 {
        GATE_BITS[0]
    } else if index < 64 {
        GATE_BITS[1]
    } else if index < 96 {
        GATE_BITS[2]
    } else {
        return;
    };
    if offset & 7 != 0 || bits >> (index % 32) & 1 == 0 {
        return;
    }
    let mut row = page::GATE;
    let (mut indices, mut rest) = GATE_INDICES;
    while indices & 0xff != index {
        indices = indices >> 8 | rest << 24;
        rest >>= 8;
        row += page::GATE_ROW_BYTES;
    }
    write(row, op & GATE_WORD);
}

/// Counts one examined call of a control variant and returns the count before it.
#[cfg(any(feature = "lost-wake-control", feature = "lost-queued-control", feature = "no-dispatch-request-control"))]
#[inline(always)]
pub(crate) fn control() -> u32 {
    let before = read(page::CONTROL);
    write(page::CONTROL, before.wrapping_add(1));
    before
}

/// The lost-wake control's first sleeper, Task 71 (Task 72's record follows it), and how many of their task-context
/// wakes of a sleeper take effect before the one whose release is skipped.
#[cfg(feature = "lost-wake-control")]
const LOST_WAKE_FIRST: u32 = TASKS + 70 * TASK_BYTES;
#[cfg(feature = "lost-wake-control")]
const LOST_WAKE_AT: u32 = 40;

/// Whether the lost-wake control skips this `+0x2c` release of the task record at `task`, a sleeper.
#[cfg(feature = "lost-wake-control")]
#[inline(always)]
pub(crate) fn lost_wake(task: u32) -> bool {
    task.wrapping_sub(LOST_WAKE_FIRST) <= TASK_BYTES && control() == LOST_WAKE_AT
}
