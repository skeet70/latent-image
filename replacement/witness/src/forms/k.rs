//! The K form over K7a's stage: C1T's sixteen words in the same order (the kernel words sit at the same addresses
//! in K7a), then the K form's own: the tasks' `semaphore_progress::LAST_WAITED` bytes, the whole
//! `dispatch_runtime.last_error`, both stock exception records' class words and the witness's fault, store,
//! diagnostic-stream and trigger words. Blocks and code sit in the fixed bank above K7a's task page.

use super::c1;
use super::task;
use crate::form::{Field, Form, Gate, StreamWord, Trigger};
use crate::page::core0;
use xm1_trace_wire::{display_progress, helper_progress, journal, semaphore_progress, witness_progress};

const DRAM: u32 = 0x4000_0000;
const CORE0: u32 = witness_progress::ALIAS | witness_progress::BASE;

const fn waited(id: u32, shift: u8) -> Field {
    Field::byte(semaphore_progress::ALIAS | (semaphore_progress::BASE + semaphore_progress::LAST_WAITED + id - 1), shift)
}

const WORDS: [StreamWord; 23] = [
    c1::WORDS[0],
    c1::WORDS[1],
    c1::WORDS[2],
    &[Field::word(CORE0 + core0::INTERRUPTED_PC)],
    c1::WORDS[4],
    c1::WORDS[5],
    c1::WORDS[6],
    c1::WORDS[7],
    c1::WORDS[8],
    c1::WORDS[9],
    c1::WORDS[10],
    c1::WORDS[11],
    c1::WORDS[12],
    c1::WORDS[13],
    c1::WORDS[14],
    c1::WORDS[15],
    // Last-waited semaphore bytes of tasks 28, 34, 59 and 73.
    &[waited(28, 0), waited(34, 8), waited(59, 16), waited(73, 24)],
    &[Field::word(journal::state::LAST_ERROR_ADDRESS)],
    &[Field::word(0x4004_f118)],
    &[Field::word(0x400d_f0d8)],
    &[Field::word(CORE0 + core0::FAULT_A)],
    &[Field::word(CORE0 + core0::STORES)],
    &[Field::word(CORE0 + core0::DIAGNOSTIC_STREAM), Field::byte(CORE0 + core0::TRIGGER, 0)],
];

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

pub static FORM: Form = Form {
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
    guard_trace: None,
    journal: Some([
        display_progress::ALIAS | (display_progress::BASE + display_progress::LAMP_CODE),
        display_progress::ALIAS | (display_progress::BASE + display_progress::LAMP_STORES),
    ]),
    record_b: 0x400d_f0d8,
    running: [0x4005_4760, 0x400e_4720],
    tasks: [super::TASK_TABLE_A, super::TASK_TABLE_B],
};
