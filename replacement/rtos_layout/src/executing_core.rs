//! The executing core, for counters that both cores write under no common lock.

/// The index of a per-core page: 0 on the core whose CP14 identity is 0x4003, else 1.
#[inline(always)]
pub fn index() -> usize {
    let identity: u32;
    unsafe { core::arch::asm!("mrc p14, 0, {}, c2, c0, 0", out(reg) identity, options(nomem, nostack, preserves_flags)) };
    (identity != 0x4003) as usize
}
