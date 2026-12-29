//! The forms. A target build selects one with `--cfg xm1_witness_form="k"` or `"c1"`.

pub mod c1;
pub mod k;

pub const TASK_TABLE_A: u32 = 0x4005_ff0c;
pub const TASK_TABLE_B: u32 = 0x400e_fecc;

/// Domain A task record `id`'s address.
pub const fn task(id: u32) -> u32 {
    TASK_TABLE_A + crate::form::TASK_RECORD_BYTES * (id - 1)
}
