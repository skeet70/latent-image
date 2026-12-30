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
pub fn prepare() { #[cfg(not(xm1_trace_null))] clean_invalidate(core::ptr::addr_of!(XM1_TRACE) as usize, XM1_TRACE_BYTES); }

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

/// Unsupported kinds and out-of-range counters are dropped and counted in the core's `rejected`.
#[cfg(target_arch = "arm")]
#[no_mangle]
pub extern "C" fn xm1_trace_record(site: u32, kind: u32, context: u32, a: u32, b: u32) {
    record_raw(site as u16, u8::try_from(kind).unwrap_or(0), context as u8, a, b);
}

#[cfg(target_arch = "arm")]
#[no_mangle]
pub extern "C" fn xm1_trace_count(counter: u32) { count(u16::try_from(counter).unwrap_or(u16::MAX)); }

#[cfg(target_arch = "arm")]
#[no_mangle]
pub extern "C" fn xm1_trace_panic(pc: u32, lr: u32, task: u32, location: u32) { panic_record(pc, lr, task, location); }

#[cfg(target_arch = "arm")]
#[no_mangle]
pub extern "C" fn xm1_trace_storage_untrusted(site: u32, command: u32, detail: u32) {
    storage_untrusted(site as u16, command, detail);
}

// ---- CPU exceptions: a hook on stock's exception dispatcher. ----
//
// Each loader's `kernel_exception_dispatch` (A `0x40cac`, B `0xd0cac`; x70view c44204c8c1
// kernel0/src/irq/exception_dispatch.c:39-58, exact) stores the 17-word fault record, logs to the
// RAM syslog (`0x41668`), calls `g_exception_hook(type, frame->pc)` when it is nonzero, then resumes
// when `g_exception_resume` is set or runs the shutdown poll `0x40df8` and spins. Each loader
// registers its hook once at startup: `cpu_process_entry(2)` returns `cpu_exception_report`
// `0x69cc6c`, which it passes to the setter `0x40c6c`/`0xd0c6c` (`xm1_kernel0_exception_hook =
// hook;`, exact C; owned loader A calls it at `0x47140`). The vectors run in the exception's mode,
// so the hook runs there too, on that mode's 512-byte stack (local://c1-mode-stacks.md).

/// The loaders' hook words: core 0 runs loader A's vectors, word `0x4004f114`, core 1 loader B's,
/// `0x400df0d4` (x70view c44204c8c1 symbols `xm1_kernel0_exception_hook`/`xm1_kernel1_exception_hook`;
/// the dispatchers load them at `0x40cf8`/`0x40cfc` and `0xd0cf8`/`0xd0cfc`, bytes).
#[cfg(target_arch = "arm")]
const EXCEPTION_HOOKS: [u32; CORES] = [0x4004_f114, 0x400d_f0d4];

// The hook: 16 bytes on the exception mode's stack (`push {r0, r1, r2, lr}`, keeping 8-byte
// alignment) around `xm1_trace_exception`, then a tail call to the stock hook it returns with the
// dispatcher's `r0`, `r1` and return address, or a return when there is none.
#[cfg(target_arch = "arm")]
core::arch::global_asm!(
    ".section .text.xm1_trace_exception_hook,\"ax\",%progbits",
    ".arm",
    ".global xm1_trace_exception_hook",
    ".type xm1_trace_exception_hook,%function",
    ".p2align 2",
    "xm1_trace_exception_hook:",
    "push {{r0, r1, r2, lr}}",
    "bl xm1_trace_exception",
    "mov r12, r0",
    "pop {{r0, r1, r2, lr}}",
    "cmp r12, #0",
    "bxeq lr",
    "bx r12",
    ".size xm1_trace_exception_hook, . - xm1_trace_exception_hook",
);

#[cfg(target_arch = "arm")]
extern "C" {
    fn xm1_trace_exception_hook();
}

/// Installs the exception hook in both loaders' hook words, as their setters do, chaining each to
/// the stock hook found there (`cpu_exception_report` once the loader registered it). Call on core
/// 0 once both loaders have started (any bank entry); a word already naming the hook is left. A
/// loader that registers its hook later replaces this one, and its core records nothing.
#[cfg(target_arch = "arm")]
pub fn install_exception_hooks() { if cfg!(xm1_trace_null) { return; }
    let entry = xm1_trace_exception_hook as unsafe extern "C" fn() as usize as u32;
    masked(|_| {
        if !ready(current_core()) {
            return;
        }
        for (core, &word) in EXCEPTION_HOOKS.iter().enumerate() {
            let cell = word as usize as *mut u32;
            // SAFETY: the loader's hook word, through the bit-30 alias both cores' dispatchers use.
            let previous = unsafe { core::ptr::read_volatile(cell) };
            if previous != entry {
                trace().set_exception_hook(core, previous);
                // SAFETY: a barrier, so the chained hook is visible before the word names the hook.
                unsafe { core::arch::asm!("dsb", options(nostack, preserves_flags)) };
                // SAFETY: the loader's hook word; a single aligned store, as its setter makes.
                unsafe { core::ptr::write_volatile(cell, entry) };
            }
        }
    });
}

/// The hook's body: records the exception on the executing core and returns the stock hook to
/// chain to. Interrupts stay masked; a call while the core is already recording records nothing.
#[cfg(target_arch = "arm")]
#[no_mangle]
pub extern "C" fn xm1_trace_exception(kind: u32, pc: u32) -> u32 {
    masked(|_| {
        let core = current_core();
        let trace = trace();
        if trace.enter_exception(core) {
            let exception = capture(kind, pc);
            let now = clock();
            trace.exception(core, now, mode_context(), &exception);
            refresh_handler_mark(core, now);
            trace.leave_exception(core);
        }
        trace.exception_hook(core)
    })
}

#[cfg(target_arch = "arm")]
fn capture(kind: u32, pc: u32) -> Exception {
    let (cpsr, spsr): (u32, u32);
    // SAFETY: reads the status words of the exception mode the dispatcher runs in.
    unsafe { core::arch::asm!("mrs {0}, cpsr", "mrs {1}, spsr", out(reg) cpsr, out(reg) spsr, options(nomem, nostack, preserves_flags)) };
    let (lr, sp) = banked(spsr);
    // The registers image 4's handlers read: IFSR/IFAR at `0x61c748`/`0x61c75c`, DFSR/DFAR at
    // `0x61c7fc`/`0x61c810` (bytes).
    let (fsr, far) = match kind {
        exception::DATA_ABORT => cp15_fault(false),
        exception::PREFETCH_ABORT => cp15_fault(true),
        _ => (0, 0),
    };
    let thumb = spsr & 0x20 != 0;
    let instruction = match kind {
        exception::UNDEFINED => instruction_at(pc, thumb),
        exception::SVC_REPORT => instruction_at(pc.wrapping_sub(if thumb { 2 } else { 4 }), thumb),
        _ => 0,
    };
    Exception { kind, pc, lr, sp, spsr, fsr, far, instruction, cpsr }
}

/// LR and SP of the mode `spsr` names (System for User), read by switching to it with interrupts
/// masked and back; 0, 0 for a mode the core does not have. Only r0-r3 carry values across the
/// switch: FIQ banks r8-r12.
#[cfg(target_arch = "arm")]
fn banked(spsr: u32) -> (u32, u32) {
    let mode = match spsr & 0x1f {
        0x10 => 0x1f,
        mode @ (0x11 | 0x12 | 0x13 | 0x17 | 0x1b | 0x1f) => mode,
        _ => return (0, 0),
    };
    let (lr, sp): (u32, u32);
    // SAFETY: switches to a mode the core has and back to the saved CPSR control bits within this
    // block; no memory or stack access happens while switched.
    unsafe {
        core::arch::asm!(
            "mrs r3, cpsr",
            "bic r2, r3, #0x1f",
            "orr r2, r2, r0",
            "orr r2, r2, #0xc0",
            "msr cpsr_c, r2",
            "mov r0, lr",
            "mov r1, sp",
            "msr cpsr_c, r3",
            inout("r0") mode => lr,
            out("r1") sp,
            out("r2") _,
            out("r3") _,
            options(nomem, nostack, preserves_flags),
        )
    };
    (lr, sp)
}

/// DFSR and DFAR, or IFSR and IFAR.
#[cfg(target_arch = "arm")]
fn cp15_fault(prefetch: bool) -> (u32, u32) {
    let (fsr, far): (u32, u32);
    if prefetch {
        // SAFETY: CP15 fault status and address reads.
        unsafe { core::arch::asm!("mrc p15, 0, {0}, c5, c0, 1", "mrc p15, 0, {1}, c6, c0, 2", out(reg) fsr, out(reg) far, options(nomem, nostack, preserves_flags)) };
    } else {
        // SAFETY: as above.
        unsafe { core::arch::asm!("mrc p15, 0, {0}, c5, c0, 0", "mrc p15, 0, {1}, c6, c0, 0", out(reg) fsr, out(reg) far, options(nomem, nostack, preserves_flags)) };
    }
    (fsr, far)
}

/// The instruction at `address`, which the core fetched just before the exception.
#[cfg(target_arch = "arm")]
fn instruction_at(address: u32, thumb: bool) -> u32 {
    // SAFETY: the core fetched from this address, so it is mapped and readable; the access is
    // aligned to the instruction set's size.
    unsafe {
        if thumb {
            let first = u32::from(core::ptr::read_volatile((address & !1) as usize as *const u16));
            if first >> 11 >= 0b11101 {
                first << 16 | u32::from(core::ptr::read_volatile(((address & !1) + 2) as usize as *const u16))
            } else {
                first
            }
        } else {
            core::ptr::read_volatile((address & !3) as usize as *const u32)
        }
    }
}

// ---- Stack marks. ----

/// Loader A's and loader B's IRQ nesting counters, which each first-level entry raises from 0 and
/// each last exit returns to 0 (literal `+0x418` of each loader's vector bodies: `0x400545a4`,
/// `0x400e4564`, bytes; reports/rtos-exception-entry-exit.md). Core 0 runs loader A's vectors.
#[cfg(target_arch = "arm")]
const NESTING: [u32; CORES] = [0x4005_45a4, 0x400e_4564];

/// Whether the caller runs a task (or the startup before the scheduler) in a mode that can mask
/// interrupts: SVC or System on a stack outside the ATCM. IRQ handlers run in SVC mode on the
/// ATCM, other exceptions in their own modes, so no handler frame is live on this core's handler
/// stack.
#[cfg(target_arch = "arm")]
fn task_context() -> bool {
    let (cpsr, sp): (u32, u32);
    // SAFETY: reads CPSR and SP.
    unsafe { core::arch::asm!("mrs {0}, cpsr", "mov {1}, sp", out(reg) cpsr, out(reg) sp, options(nomem, nostack, preserves_flags)) };
    matches!(cpsr & 0x1f, 0x13 | 0x1f) && !ATCM.contains(&sp)
}

/// Paints the executing core's handler stack `[HANDLER_STACK_BOTTOM, HANDLER_PAINT_END)` with
/// `HANDLER_PAINT` once, from task context, `PAINT_CHUNK_WORDS` words per span with IRQ and FIQ
/// masked. A masked task cannot be interrupted on its core, and no handler frame lies below it
/// (`task_context`, and the loader's nesting counter reads 0 in each span), so no live frame is
/// painted over; the other core cannot reach this core's ATCM. A handler between spans returns
/// before the next one. The saved-SP word at `0x70001ffc` is left as it is.
#[cfg(target_arch = "arm")]
fn paint_handler_stack(core: usize) {
    let trace = trace();
    if trace.handler_painted(core) != 0 || !task_context() {
        return;
    }
    let mut at = HANDLER_STACK_BOTTOM;
    while at < HANDLER_PAINT_END {
        let end = (at + 4 * PAINT_CHUNK_WORDS).min(HANDLER_PAINT_END);
        let painted = masked(|_| {
            // SAFETY: the loader's nesting counter, a word both cores' loaders keep in region 1.
            if unsafe { core::ptr::read_volatile(NESTING[core] as usize as *const u32) } != 0 {
                return false;
            }
            let mut word = at;
            while word < end {
                // SAFETY: this core's ATCM handler stack, which no frame uses during the span.
                unsafe { core::ptr::write_volatile(word as usize as *mut u32, HANDLER_PAINT) };
                word += 4;
            }
            true
        });
        if !painted {
            return;
        }
        at = end;
    }
    masked(|_| trace.set_handler_painted(core, HANDLER_PAINT_END - HANDLER_STACK_BOTTOM));
}

/// Raises the executing core's handler mark from a scan of its painted handler stack; nothing
/// before it is painted.
#[cfg(target_arch = "arm")]
fn refresh_handler_mark(core: usize, now: u32) {
    let trace = trace();
    let painted = trace.handler_painted(core);
    if painted == 0 {
        return;
    }
    // SAFETY: this core's ATCM handler stack, read only.
    let used = painted_use(HANDLER_STACK_BOTTOM, HANDLER_PAINT_END, HANDLER_STACK_TOP, HANDLER_PAINT, |at| unsafe {
        core::ptr::read_volatile(at as usize as *const u32)
    });
    masked(|_| trace.raise_mark(core, used, now, painted));
}

/// Paints the executing core's handler stack if it is due, then raises its handler mark and, on
/// core 0, the marks of the bank's painted stacks (task 43's, the menu engine's), read through
/// core 0's own cached view. Milestones call it; the bank may call it at any other point.
#[cfg(target_arch = "arm")]
pub fn refresh_stack_marks() { if cfg!(xm1_trace_null) { return; }
    let core = current_core();
    paint_handler_stack(core);
    let now = clock();
    refresh_handler_mark(core, now);
    if core != 0 {
        return;
    }
    // SAFETY: the C1 bank defines it with this signature.
    let config = unsafe { xm1_trace_config() };
    for (id, stack) in [(mark::TASK43, config.task43_stack), (mark::MENU_ENGINE, config.menu_engine_stack)] {
        // SAFETY: the bank's word holding the stack's base, or nothing when the stack is direct.
        let base = if stack.indirect { unsafe { core::ptr::read_volatile(stack.base as usize as *const u32) } } else { stack.base };
        if base == 0 || stack.bytes == 0 {
            continue;
        }
        let top = base + stack.bytes;
        // SAFETY: the bank's painted stack, read only.
        let used = painted_use(base, top, top, stack.paint, |at| unsafe { core::ptr::read_volatile(at as usize as *const u32) });
        masked(|_| trace().raise_mark(id, used, now, base));
    }
}
