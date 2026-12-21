//! The forms. A target build selects one with `--cfg xm1_witness_form="k"` or `"c1"`.

pub mod c1;
pub mod k;

/// Domain A task record `id`'s address (`0x4005ff0c`, 0x38 per slot), with slot `id`.
pub const fn task(id: u32) -> u32 {
    0x4005_ff0c + 0x38 * (id - 1)
}
