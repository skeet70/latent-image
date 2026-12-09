//! The bank's instance and everything that touches the machine: the uncached alias, CP14/CPSR reads,
//! cache maintenance, the bank's link-time configuration and the C entries.

use super::*;

#[cfg_attr(target_arch = "arm", no_mangle)]
pub static XM1_TRACE: Xm1Trace = Xm1Trace::new();

#[cfg(target_arch = "arm")]
fn uncached<T>(value: &'static T) -> &'static T {
    // SAFETY: the bit-30 alias names the same DRAM as `value` (MPU region 1 on both cores,
    // E-XM1-MPU-BOOT-RECORD-150, E-XM1-MPU-CORE1-REGION1-150) and `T` is made of atomics only, so a
    // shared reference through it is sound.
    unsafe { &*(((value as *const T as usize) | 0x4000_0000) as *const T) }
}

#[cfg(not(target_arch = "arm"))]
fn uncached<T>(value: &'static T) -> &'static T { value }

pub(crate) fn trace() -> &'static Xm1Trace { uncached(&XM1_TRACE) }

/// The owned clock, a direct call into the bank (no stored function pointer on any record path).
#[cfg(target_arch = "arm")]
pub(crate) fn clock() -> u32 {
    // SAFETY: the C1 bank defines it with this signature; interrupt-safe, no side effects.
    unsafe { xm1_trace_read_clock() }
}

#[cfg(not(target_arch = "arm"))]
pub(crate) fn clock() -> u32 { 0 }

/// The executing core: CP14 `c2,c0,0` reads `0x4003` on core 0 (stock helper `0x427b8`,
/// reports/replacement-inventory-baseline.md; E-BODY-B-CPU-IDENTITY-150), any other value core 1.
#[cfg(target_arch = "arm")]
pub fn current_core() -> usize {
    let value: u32;
    // SAFETY: a CP14 debug identity read without side effects, as `replacement/loader_prefix/src.rs`.
    unsafe { core::arch::asm!("mrc p14, 0, {0}, c2, c0, 0", out(reg) value, options(nomem, nostack, preserves_flags)) };
    usize::from(value != 0x4003)
}

#[cfg(not(target_arch = "arm"))]
pub fn current_core() -> usize { 0 }

/// Each core's ATCM, `[0x70000000, 0x70002000)`: record 1/2 program it at `0x18c4`/`0x118c4`
/// (literal `0x70000000` at `0x1acc`/`0x11acc`, size 8 KiB) and load the mode SPs below the
/// literal `0x70002000` at `0x1ad0`/`0x11ad0`. The loaders' IRQ entry (`0x40204`/`0xd0204`) runs
/// handlers in SVC mode and moves the first level onto `0x70002000` (literal `0x40370`/`0xd0370`,
/// load at `+0x250`), so an SVC caller on this window is in IRQ context; tasks run on RAM stacks.
#[cfg_attr(not(target_arch = "arm"), allow(dead_code))]
const ATCM: core::ops::Range<u32> = 0x7000_0000..0x7000_2000;

/// The context of a caller that knows no task: the CPSR mode's interrupt code (SVC on the ATCM
/// IRQ stack counts as IRQ), else 0.
#[cfg(target_arch = "arm")]
pub fn mode_context() -> u8 {
    let cpsr: u32;
    let sp: u32;
    // SAFETY: reading CPSR and SP has no side effects.
    unsafe {
        core::arch::asm!("mrs {0}, cpsr", "mov {1}, sp", out(reg) cpsr, out(reg) sp, options(nomem, nostack, preserves_flags))
    };
    context_of(cpsr, sp)
}

#[cfg_attr(not(target_arch = "arm"), allow(dead_code))]
pub(crate) fn context_of(cpsr: u32, sp: u32) -> u8 {
    match cpsr & 0x1f {
        0x12 => context::IRQ,
        0x13 if ATCM.contains(&sp) => context::IRQ,
        0x11 => context::FIQ,
        0x17 => context::ABORT,
        0x1b => context::UNDEFINED,
        _ => context::UNKNOWN,
    }
}

#[cfg(not(target_arch = "arm"))]
pub fn mode_context() -> u8 { context::UNKNOWN }

/// The caller's pc and lr.
#[cfg(target_arch = "arm")]
#[inline(always)]
pub fn registers() -> (u32, u32) {
    let (pc, lr): (u32, u32);
    // SAFETY: copies two core registers.
    unsafe { core::arch::asm!("mov {0}, pc", "mov {1}, lr", out(reg) pc, out(reg) lr, options(nomem, nostack, preserves_flags)) };
    (pc, lr)
}

/// Runs `f` with IRQ and FIQ masked on the executing core and restores the saved CPSR control
/// bits. `f` learns whether the masking may not have taken: the caller is in User mode, where
/// `cpsid` does nothing, or CPSR read back after `cpsid` shows I or F clear. [INFERENCE: that User
/// mode reads its mode bits back through `mrs`; the second test covers a read that does not.]
#[cfg(target_arch = "arm")]
pub(crate) fn masked<R>(f: impl FnOnce(bool) -> R) -> R {
    let (saved, after): (u32, u32);
    // SAFETY: saving CPSR and masking interrupts on this core; no memory is touched, and the asm is
    // not marked `nomem`, so it orders the compiler's accesses like a barrier.
    unsafe { core::arch::asm!("mrs {0}, cpsr", "cpsid if", "mrs {1}, cpsr", out(reg) saved, out(reg) after, options(nostack, preserves_flags)) };
    let result = f(saved & 0x1f == 0x10 || after & 0xc0 != 0xc0);
    // SAFETY: restores the mode and mask bits saved above, in the same mode.
    unsafe { core::arch::asm!("msr cpsr_c, {0}", in(reg) saved, options(nostack)) };
    result
}

#[cfg(not(target_arch = "arm"))]
pub(crate) fn masked<R>(f: impl FnOnce(bool) -> R) -> R { f(false) }

#[cfg(target_arch = "arm")]
extern "Rust" {
    /// Defined `#[no_mangle]` by the C1 bank; cheap and never records.
    fn xm1_trace_config() -> Config<'static>;
    /// Defined `#[no_mangle]` by the C1 bank: the owned clock that `Config::clock` describes;
    /// interrupt-safe and free of side effects.
    fn xm1_trace_read_clock() -> u32;
}

/// Whether the executing core may record; called with interrupts masked. The first core-0 entry
/// point to find no header cleans and invalidates core 0's data-cache lines over the structure (the
/// first stage zero-fills BSS through the cached view, so dirty lines could later be evicted over
/// alias writes), then writes the header and both cores' initialisation records, magic last. Core 1
/// drops until the header exists.
pub(crate) fn ready(core: usize) -> bool {
    let trace = trace();
    if trace.header.magic.load(Ordering::Acquire) == MAGIC {
        return true;
    }
    #[cfg(target_arch = "arm")]
    {
        if core != 0 {
            saturating_increment(&trace.status[core].pre_init_dropped);
            return false;
        }
        // SAFETY: the C1 bank defines it with this signature.
        let config = unsafe { xm1_trace_config() };
        clean_invalidate(core::ptr::addr_of!(XM1_TRACE) as usize, XM1_TRACE_BYTES);
        trace.initialize(&Setup {
            base: core::ptr::addr_of!(XM1_TRACE) as usize as u32,
            build_id: config.build_id,
            clock: config.clock,
            now: clock(),
            halt_records: config.halt_records,
        });
    }
    #[cfg(not(target_arch = "arm"))]
    let _ = core;
    true
}

/// Cleans and invalidates core 0's data-cache lines over `XM1_TRACE`. The bank calls it on core 0
/// after zero-filling BSS and before any direct-call stub can count: stubs write through the alias
/// without initialising the trace, and a later clean (the lazy initialisation's) would otherwise
/// write zero-filled dirty lines over their counts.
#[cfg(target_arch = "arm")]
pub fn prepare() { clean_invalidate(core::ptr::addr_of!(XM1_TRACE) as usize, XM1_TRACE_BYTES); }

/// DCCIMVAC per 32-byte line over `[start, start + bytes)`, then DSB.
#[cfg(target_arch = "arm")]
fn clean_invalidate(start: usize, bytes: usize) {
    let mut line = start & !31;
    while line < start + bytes {
        // SAFETY: architected CP15 cache maintenance by address on memory this crate owns.
        unsafe { core::arch::asm!("mcr p15, 0, {0}, c7, c14, 1", in(reg) line, options(nostack, preserves_flags)) };
        line += 32;
    }
    // SAFETY: a barrier.
    unsafe { core::arch::asm!("dsb", options(nostack, preserves_flags)) };
}

/// C entries for assembly paths; a kind byte outside 1..=0x7f is ignored.
#[cfg(target_arch = "arm")]
#[no_mangle]
pub extern "C" fn xm1_trace_record(site: u32, kind: u32, context: u32, a: u32, b: u32) {
    if (1..0x80).contains(&kind) {
        record_raw(site as u16, kind as u8, context as u8, a, b);
    }
}

#[cfg(target_arch = "arm")]
#[no_mangle]
pub extern "C" fn xm1_trace_count(counter: u32) {
    if counter <= u16::MAX as u32 {
        count(counter as u16);
    }
}

#[cfg(target_arch = "arm")]
#[no_mangle]
pub extern "C" fn xm1_trace_panic(pc: u32, lr: u32, task: u32, location: u32) { panic_record(pc, lr, task, location); }

#[cfg(target_arch = "arm")]
#[no_mangle]
pub extern "C" fn xm1_trace_storage_untrusted(site: u32, command: u32, detail: u32) {
    storage_untrusted(site as u16, command, detail);
}
