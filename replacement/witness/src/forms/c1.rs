//! The C1T form: C1Telemetry's word list and spans, one frame of sixteen words in the architect's priority order.
//! Code sits in the loaders' retired fill (A `[0x4a570,0x4a9c0)`, B `[0xda530,0xda980)`), core 0's block at A
//! `0x4a9c0`, core 1's at B `0xda980`, each read through the loader window's uncached alias.

use super::task;
use crate::form::{Field, Form, Gate, StreamWord};

const DRAM: u32 = 0x4000_0000;
const CORE0: u32 = 0x4004_a9c0;

/// S1: the low bytes of machines 1, 2, 3 and 5.
pub const GATE_STATES: StreamWord =
    &[Field::byte(DRAM | 0x0097_2e8a, 0), Field::byte(DRAM | 0x0097_2e8c, 8), Field::byte(DRAM | 0x0097_2e8e, 16), Field::byte(DRAM | 0x0097_2e92, 24)];

/// S7: the state bytes of tasks 28, 34, 59 and 73.
pub const STATES: StreamWord =
    &[Field::byte(task(28) + 0x0c, 0), Field::byte(task(34) + 0x0c, 8), Field::byte(task(59) + 0x0c, 16), Field::byte(task(73) + 0x0c, 24)];

/// S6: reschedule A, dispatch-enabled A, handler context A, the low byte of `dispatch_runtime.last_error`.
pub const SCHEDULER: StreamWord =
    &[Field::byte(0x4005_46d8, 0), Field::byte(0x4005_4764, 8), Field::byte(0x4005_45a4, 16), Field::byte(0x40a0_f82c, 24)];

/// S4: timer counts A and B, the global lock, channel 0x3b's buffered count.
pub const COUNTS: StreamWord =
    &[Field::byte(0x4005_4778, 0), Field::byte(0x400e_4738, 8), Field::byte(0x400c_0804, 16), Field::byte(0x4005_a760, 24)];

/// S5: the low halves of running A and B.
pub const RUNNING: StreamWord = &[Field::half(0x4005_4760, 0), Field::half(0x400e_4720, 16)];

/// S3: the low halves of g_tick_now A and B.
pub const TICK_NOW: StreamWord = &[Field::half(0x4005_4770, 0), Field::half(0x400e_4730, 16)];

/// S8: the pool cursor's low half, Task 1's state byte, reschedule B.
pub const POOL: StreamWord = &[Field::half(DRAM | 0x0089_ea98, 0), Field::byte(task(1) + 0x0c, 16), Field::byte(0x400e_4698, 24)];

pub const WORDS: [StreamWord; 16] = [
    &[Field::STATUS],
    GATE_STATES,
    &[Field::PROGRESS],
    &[Field::word(CORE0 + crate::page::core0::INTERRUPTED_PC)],
    // Queue links (T+0x00) of tasks 59, 73 and 34.
    &[Field::word(task(59))],
    &[Field::word(task(73))],
    &[Field::word(task(34))],
    STATES,
    SCHEDULER,
    COUNTS,
    RUNNING,
    &[Field::word(crate::bus::TICK_CELL)],
    TICK_NOW,
    &[Field::word(task(1))],
    &[Field::word(task(28))],
    POOL,
];

pub static FORM: Form = Form {
    core0: CORE0,
    core0_bytes: 0x80,
    core1: 0x400d_a980,
    core1_bytes: 0x40,
    words: &WORDS,
    gate: Gate { mask: DRAM | 0x0095_70ac, machine2: DRAM | 0x0097_2e8c, machine5: DRAM | 0x0097_2e92, task1_state: task(1) + 0x0c },
    gate_states: GATE_STATES,
    // The shared ring `0x400a0800`'s write index halfword (+0x1e).
    syslog_index: Some(0x400a_081e),
    trigger: None,
    guard: None,
    check: None,
    journal: None,
    record_a: 0x4004_f118,
    record_b: 0x400d_f0d8,
    running: [0x4005_4760, 0x400e_4720],
    tasks: [super::TASK_TABLE_A, super::TASK_TABLE_B],
};
