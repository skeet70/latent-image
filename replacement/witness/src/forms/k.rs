//! The K form: the words a lost wake and a lost switch are told apart by first, then the rest of C1T's words (the kernel
//! words sit at the same addresses in the K images), then the K form's own: the tasks' `semaphore_progress::LAST_WAITED`
//! bytes, the whole `dispatch_runtime.last_error`, both stock exception records' class words and the witness's fault,
//! store, diagnostic-stream and trigger words. Blocks and code sit in the fixed bank above K7a's task page.

use super::c1;
use super::task;
use crate::form::{Field, Form, Gate, GuardWords, StreamWord, Trigger};
use crate::page::{check, core0};
use xm1_trace_wire::{core1_regions, dispatch_progress, display_progress, guard_progress, helper_progress, journal, scheduler_progress, semaphore_progress, witness_progress};

const DRAM: u32 = 0x4000_0000;
pub(crate) const CORE0: u32 = witness_progress::ALIAS | witness_progress::BASE;

const fn waited(id: u32, shift: u8) -> Field {
    Field::byte(semaphore_progress::ALIAS | (semaphore_progress::BASE + semaphore_progress::LAST_WAITED + id - 1), shift)
}

/// The low halves of running and selected A.
const TASK_A: StreamWord = &[Field::half(0x4005_4760, 0), Field::half(0x4005_4768, 16)];
/// K9's last list change and K10's last switch.
const LASTS: StreamWord = &[
    Field::list_change(scheduler_progress::ALIAS | (scheduler_progress::BASE + scheduler_progress::LAST), 0),
    Field::switch(dispatch_progress::ALIAS | (dispatch_progress::BASE + dispatch_progress::LAST), 16),
];
/// The low halves of running and selected B.
const TASK_B: StreamWord = &[Field::half(0x400e_4720, 0), Field::half(0x400e_4728, 16)];

/// `Replacement.Witness.Decode.statusFields` names the first `NAMED_WORDS`.
pub const NAMED_WORDS: usize = 14;

const WORDS: [StreamWord; 28] = [
    &[Field::STATUS],
    c1::GATE_STATES,
    &[Field::PROGRESS],
    &[Field::word(CORE0 + core0::INTERRUPTED_PC)],
    TASK_A,
    LASTS,
    // Queue link (T+0x00) of task 59.
    &[Field::word(task(59))],
    c1::STATES,
    c1::SCHEDULER,
    c1::COUNTS,
    TASK_B,
    &[Field::word(GUARD.last)],
    &[Field::word(GUARD.entry)],
    &[Field::half(GUARD.backup_requests, 0), Field::byte(GUARD.start_status, 16)],
    // Queue links of tasks 73 and 34.
    &[Field::word(task(73))],
    &[Field::word(task(34))],
    &[Field::word(crate::bus::TICK_CELL)],
    c1::TICK_NOW,
    &[Field::word(task(1))],
    &[Field::word(task(28))],
    c1::POOL,
    // Last-waited semaphore bytes of tasks 28, 34, 59 and 73.
    &[waited(28, 0), waited(34, 8), waited(59, 16), waited(73, 24)],
    &[Field::word(journal::state::LAST_ERROR_ADDRESS)],
    &[Field::word(0x4004_f118)],
    &[Field::word(0x400d_f0d8)],
    &[Field::word(CORE0 + core0::FAULT_A)],
    &[Field::word(CORE0 + core0::STORES)],
    &[Field::word(CORE0 + core0::DIAGNOSTIC_STREAM), Field::byte(CORE0 + core0::TRIGGER, 0)],
];

const GUARD: GuardWords = GuardWords {
    last: guard_progress::ALIAS | (guard_progress::BASE + guard_progress::LAST),
    entry: guard_progress::ALIAS | (guard_progress::BASE + guard_progress::ENTRY),
    backup_requests: guard_progress::ALIAS | guard_progress::BACKUP_REQUESTS,
    start_status: guard_progress::ALIAS | guard_progress::START_STATUS,
};

/// Word 1 (the tick word) of each `helper_progress::USB_TASKS` row.
const USB_ROW_WORDS: [u32; helper_progress::USB_TASKS.len()] = {
    let mut words = [0; helper_progress::USB_TASKS.len()];
    let mut row = 0;
    while row < words.len() {
        words[row] = helper_progress::ALIAS
            | (helper_progress::BASE + helper_progress::USB_GATE + row as u32 * helper_progress::GATE_ROW_BYTES + 4);
        row += 1;
    }
    words
};

/// Core 0's block, and core 1's behind the Core1Regions page, which core 1 already writes.
pub const CHECK_BLOCKS: [u32; 2] = [CORE0 + core0::CHECK, core1_regions::ALIAS | (core1_regions::BASE + core1_regions::BYTES)];
const _: () = assert!(CHECK_BLOCKS[1] + check::BYTES <= 0x40a5_b200);

pub static FORM: Form = K;
/// The K form with the runtime-helper check.
pub static CHECKED: Form = Form { check: Some(CHECK_BLOCKS), ..K };

const K: Form = Form {
    core0: CORE0,
    core0_bytes: witness_progress::BYTES,
    core1: witness_progress::ALIAS | witness_progress::CORE1,
    core1_bytes: witness_progress::CORE1_BYTES,
    words: &WORDS,
    gate: Gate { mask: DRAM | 0x0095_70ac, machine2: DRAM | 0x0097_2e8c, machine5: DRAM | 0x0097_2e92, task1_state: task(1) + 0x0c },
    gate_states: c1::GATE_STATES,
    syslog_index: None,
    trigger: Some(Trigger {
        phase: journal::STARTUP_RECEIPT_PHASE,
        played: journal::STARTUP_WRITTEN_PHASES.1,
        helper_magic: helper_progress::ALIAS | helper_progress::MAGIC_WORD,
        helper_magic_value: helper_progress::MAGIC,
        row_words: USB_ROW_WORDS,
        diagnostic_stream: 0x40a5_b5ec,
    }),
    guard: Some(GUARD),
    check: None,
    journal: Some([
        display_progress::ALIAS | (display_progress::BASE + display_progress::LAMP_CODE),
        display_progress::ALIAS | (display_progress::BASE + display_progress::LAMP_STORES),
    ]),
    record_a: 0x4004_f118,
    record_b: 0x400d_f0d8,
    running: [0x4005_4760, 0x400e_4720],
    tasks: [super::TASK_TABLE_A, super::TASK_TABLE_B],
};
