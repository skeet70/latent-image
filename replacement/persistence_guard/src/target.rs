//! The published refusers: one A32 trampoline per guard. On the stock caller's stack it saves only
//! r4 and r5 (8 bytes, `CALLER_STACK_BYTES`), then masks IRQ and FIQ and moves to its core's guard
//! stack, where it calls `xm1_c1_guard_refuse(index, frame)`; it returns that status to the stock
//! caller with the caller's stack pointer and interrupt mask restored. `frame` is
//! `[r0, r1, r2, r3, cpsr, caller sp, r12, lr]`; the caller's stack arguments start at caller sp + 8.
//! Interrupts stay masked throughout, so one guard stack per core is never entered twice.

use crate::{refuse_at, symbol_is, Frame, Memory, GUARD_STACK_BYTES};
#[cfg(not(guard_rtb4))]
use crate::{Sink, ENTRIES};

#[cfg(guard_rtb4)]
#[path = "rtb4_trace.rs"]
mod rtb4_trace;

/// Each core's guard stack: core 0 (CP14 c2,c0,0 reads 0x4003) the first, core 1 the second.
#[no_mangle]
#[used]
#[cfg_attr(guard_rtb4, link_section = ".data.rtb4_guard_stacks")]
static mut XM1_C1_GUARD_STACKS: [[u64; GUARD_STACK_BYTES / 8]; 2] = [[0; GUARD_STACK_BYTES / 8]; 2];

macro_rules! trampolines {
    ($($symbol:literal = $index:literal),* $(,)?) => {
        $(const _: () = assert!(symbol_is($index, $symbol));)*
        core::arch::global_asm!(
            ".section .text.xm1_c1_guards,\"ax\",%progbits",
            ".arm",
            $(
                concat!(".global ", $symbol),
                concat!(".type ", $symbol, ",%function"),
                ".p2align 2",
                concat!($symbol, ":"),
                "push {{r4, r5}}",
                "mrs r4, cpsr",
                "cpsid if",
                "mov r5, sp",
                "mrc p14, 0, r12, c2, c0, 0",
                "sub r12, r12, #0x4000",
                "cmp r12, #3",
                "ldreq r12, 1f",
                "ldrne r12, 2f",
                "mov sp, r12",
                "push {{r4, r5, r12, lr}}",
                "push {{r0, r1, r2, r3}}",
                concat!("mov r0, #", stringify!($index)),
                "mov r1, sp",
                "bl xm1_c1_guard_refuse",
                "add sp, sp, #16",
                "pop {{r4, r5, r12, lr}}",
                "mov sp, r5",
                "msr cpsr_c, r4",
                "pop {{r4, r5}}",
                "bx lr",
                "1: .word XM1_C1_GUARD_STACKS + {stack}",
                "2: .word XM1_C1_GUARD_STACKS + 2 * {stack}",
                concat!(".size ", $symbol, ", . - ", $symbol),
            )*
            stack = const GUARD_STACK_BYTES,
        );
    };
}

#[cfg(not(guard_issuers_only))]
trampolines!(
    "xm1_c1_guard_write_physical_blocks" = 0,
    "xm1_c1_guard_erase_physical_blocks" = 1,
    "xm1_c1_guard_write_mapped_blocks" = 2,
    "xm1_c1_guard_erase_mapped_blocks" = 3,
    "xm1_c1_guard_write_mapped_blocks_default" = 4,
    "xm1_c1_guard_write_mapped_bytes" = 5,
    "xm1_c1_guard_raw_erase" = 6,
    "xm1_c1_guard_raw_write" = 7,
    "xm1_c1_guard_trailer_erase" = 8,
    "xm1_c1_guard_firmware_write" = 9,
    "xm1_c1_guard_configuration_flush_all" = 10,
    "xm1_c1_guard_configuration_flush" = 11,
);

// The flash charger guard: refuses every `flash_start_output` call.
#[cfg(not(guard_issuers_only))]
trampolines!("xm1_c1_guard_flash_start_output" = 18);

// The backup guard: on `ADMIT` (an admitted triple, `XM1_C1_GUARD_BACKUP_ADMITTED`) it restores the caller's registers, stack and
// interrupt mask, replays the entry's displaced `push {r4, r5, r11, lr}` (0xe92d4830) and continues
// at 0x6a59bc, so stock writes exactly as if unguarded.
#[cfg(not(guard_issuers_only))]
const _: () = assert!(symbol_is(17, "xm1_c1_guard_backup_write"));
#[cfg(not(guard_issuers_only))]
core::arch::global_asm!(
    ".section .text.xm1_c1_guards,\"ax\",%progbits",
    ".arm",
    ".global xm1_c1_guard_backup_write",
    ".type xm1_c1_guard_backup_write,%function",
    ".p2align 2",
    "xm1_c1_guard_backup_write:",
    "push {{r4, r5}}",
    "mrs r4, cpsr",
    "cpsid if",
    "mov r5, sp",
    "mrc p14, 0, r12, c2, c0, 0",
    "sub r12, r12, #0x4000",
    "cmp r12, #3",
    "ldreq r12, 1f",
    "ldrne r12, 2f",
    "mov sp, r12",
    "push {{r4, r5, r12, lr}}",
    "push {{r0, r1, r2, r3}}",
    "mov r0, #17",
    "mov r1, sp",
    "bl xm1_c1_guard_refuse",
    "mov r12, #0x80000000",
    "cmp r0, r12",
    "beq 3f",
    "add sp, sp, #16",
    "pop {{r4, r5, r12, lr}}",
    "mov sp, r5",
    "msr cpsr_c, r4",
    "pop {{r4, r5}}",
    "bx lr",
    "3: pop {{r0, r1, r2, r3}}",
    "pop {{r4, r5, r12, lr}}",
    "mov sp, r5",
    "msr cpsr_c, r4",
    "pop {{r4, r5}}",
    "push {{r4, r5, r11, lr}}",
    "ldr pc, 4f",
    "1: .word XM1_C1_GUARD_STACKS + {stack}",
    "2: .word XM1_C1_GUARD_STACKS + 2 * {stack}",
    "4: .word 0x006a59bc",
    ".size xm1_c1_guard_backup_write, . - xm1_c1_guard_backup_write",
    stack = const GUARD_STACK_BYTES,
);

// The FIFO-control mask over `orr r3, r3, r1` at 0x64c5e0 (r1 the local, r3 FIFO_CONTROL's upper
// half; `fifo_control_value`). A zero upper half replays the `orr` and continues at the store
// 0x64c5e4 with no stack. A nonzero one is counted and recorded on the guard stack, which returns
// the value to store; r1 and r12 are dead after the store, the flags unused.
// S2 controls (never shipped) run first on every FIFO-control store, on Task 34: `guard_late_panel` sleeps 10
// ticks at a time (`FUN_00723ce8`) until kernel tick 2100, holding Task 34's transfers and its panel reply past the
// lamp's arming tick; `guard_spin_control` spins forever above Task 28's priority.
#[cfg(guard_late_panel)]
macro_rules! fifo_prelude { () => { concat!(
    "push {{r0, r1, r2, r3, r12, lr}}\n",
    "7: movw r12, #0x0800\n movt r12, #0x400c\n ldr r12, [r12]\n movw r0, #2100\n cmp r12, r0\n bhs 8f\n",
    "mov r0, #10\n movw r12, #0x3ce8\n movt r12, #0x72\n blx r12\n b 7b\n",
    "8: pop {{r0, r1, r2, r3, r12, lr}}\n") } }
#[cfg(guard_spin_control)]
macro_rules! fifo_prelude { () => { "9: b 9b\n" } }
#[cfg(not(any(guard_late_panel, guard_spin_control)))]
macro_rules! fifo_prelude { () => { "" } }
// The clean path: the replayed `orr`, then the continuation. With `guard_s2_progress` it first counts itself in the
// `FIFO_GUARD` progress row (entered and returned, the first and last kernel tick) using only the dead r1 and r12;
// concurrent entries may lose a count.
#[cfg(guard_s2_progress)]
macro_rules! fifo_clean { () => { concat!(
    "bne 5f\n orr r3, r3, r1\n",
    "movw r12, #{fifo_low}\n movt r12, #{fifo_high}\n",
    "ldr r1, [r12]\n add r1, r1, #1\n str r1, [r12]\n str r1, [r12, #4]\n cmp r1, #1\n",
    "movw r1, #0x0800\n movt r1, #0x400c\n ldr r1, [r1]\n streq r1, [r12, #8]\n str r1, [r12, #12]\n",
    "ldr pc, 3f\n5:\n") } }
#[cfg(not(guard_s2_progress))]
macro_rules! fifo_clean { () => { "orreq r3, r3, r1\n ldreq pc, 3f\n@ {fifo_low} {fifo_high}\n" } }
#[cfg(guard_s2_progress)]
const FIFO_ROW: u32 = {
    use xm1_trace_wire::display_progress::*;
    ALIAS | (BASE + ENTRY_ROW_BYTES * FIFO_GUARD)
};
#[cfg(not(guard_s2_progress))]
const FIFO_ROW: u32 = 0;

#[cfg(all(not(guard_issuers_only), not(guard_fifo_forced)))]
const _: () = assert!(symbol_is(19, "xm1_c1_guard_fifo_control"));
#[cfg(all(not(guard_issuers_only), not(guard_fifo_forced)))]
core::arch::global_asm!(
    ".section .text.xm1_c1_guards,\"ax\",%progbits",
    ".arm",
    ".global xm1_c1_guard_fifo_control",
    ".type xm1_c1_guard_fifo_control,%function",
    ".p2align 2",
    "xm1_c1_guard_fifo_control:",
    fifo_prelude!(),
    "lsrs r12, r1, #16",
    fifo_clean!(),
    "push {{r4, r5}}",
    "mrs r4, cpsr",
    "cpsid if",
    "mov r5, sp",
    "mrc p14, 0, r12, c2, c0, 0",
    "sub r12, r12, #0x4000",
    "cmp r12, #3",
    "ldreq r12, 1f",
    "ldrne r12, 2f",
    "mov sp, r12",
    "push {{r4, r5, r12, lr}}",
    "push {{r0, r1, r2, r3}}",
    "mov r0, #19",
    "mov r1, sp",
    "bl xm1_c1_guard_refuse",
    "mov r3, r0",
    "ldr r0, [sp]",
    "ldr r2, [sp, #8]",
    "add sp, sp, #16",
    "pop {{r4, r5, r12, lr}}",
    "mov sp, r5",
    "msr cpsr_c, r4",
    "pop {{r4, r5}}",
    "ldr pc, 3f",
    "1: .word XM1_C1_GUARD_STACKS + {stack}",
    "2: .word XM1_C1_GUARD_STACKS + 2 * {stack}",
    "3: .word 0x0064c5e4",
    ".size xm1_c1_guard_fifo_control, . - xm1_c1_guard_fifo_control",
    stack = const GUARD_STACK_BYTES,
    fifo_low = const FIFO_ROW & 0xffff,
    fifo_high = const FIFO_ROW >> 16,
);

trampolines!(
    "xm1_c1_guard_write_pages" = 12,
    "xm1_c1_guard_write_pages_dma" = 13,
    "xm1_c1_guard_write_transfer" = 14,
    "xm1_c1_guard_erase_block" = 15,
    "xm1_c1_guard_erase_repeated" = 16,
);

struct Guest;

impl Memory for Guest {
    fn read(&self, address: u32) -> u32 {
        // SAFETY: a stock structure the guarded caller passed, or a stock word named in `lib.rs`;
        // all are mapped and word-aligned in the composed image.
        unsafe { core::ptr::read_volatile(address as usize as *const u32) }
    }

    fn write(&mut self, address: u32, value: u32) {
        // SAFETY: an out-parameter word the stock function itself stores on its failure path.
        unsafe { core::ptr::write_volatile(address as usize as *mut u32, value) }
    }

    fn write_byte(&mut self, address: u32, value: u8) {
        // SAFETY: as `write`, a byte out-parameter.
        unsafe { core::ptr::write_volatile(address as usize as *mut u8, value) }
    }
}

/// One budgeted trace site per guard: owned counter 32 + `ENTRIES` index, every refusal counted,
/// the first eight per core per boot in the rings (`xm1_trace::Budgeted`).
#[cfg(not(guard_rtb4))]
const BUDGETS: [xm1_trace::Budgeted; ENTRIES.len()] = {
    let mut budgets = [xm1_trace::Budgeted::new(0, 32); ENTRIES.len()];
    let mut index = 0;
    while index < ENTRIES.len() {
        budgets[index] = xm1_trace::Budgeted::new(ENTRIES[index].site, 32 + index as u16);
        index += 1;
    }
    budgets
};

#[cfg(not(guard_rtb4))]
fn budget(site: u16) -> xm1_trace::Budgeted {
    BUDGETS.get(usize::from(site.wrapping_sub(ENTRIES[0].site))).copied().unwrap_or(BUDGETS[0])
}

#[cfg(not(guard_rtb4))]
struct Trace;

#[cfg(not(guard_rtb4))]
impl Sink for Trace {
    fn persist_refused_from(&mut self, site: u16, return_address: u32, target: u32, op: u8, record_kind: u8, layer: u8, offset: u32, length: u32) {
        budget(site).persist_refused_from(0, return_address, target, op, record_kind, layer, offset, length);
    }

    fn admitted(&mut self, site: u16, return_address: u32, target: u32) {
        budget(site).record(xm1_trace::Kind::RetainedEnter, 0, target, return_address);
    }

    fn storage_untrusted(&mut self, site: u16, command: u32, detail: u32) {
        xm1_trace::storage_untrusted(site, command, detail);
    }

    fn masked(&mut self, site: u16, target: u32, local: u32) {
        budget(site).record(xm1_trace::Kind::RetainedEnter, 0, target, local);
    }
}

/// # Safety
///
/// Called only by the trampolines above: `index` is one of their literals and `frame` their eight
/// saved words on the guard stack.
#[no_mangle]
pub unsafe extern "C" fn xm1_c1_guard_refuse(index: u32, frame: *const u32) -> i32 {
    // SAFETY: the trampoline's eight saved words.
    let word = |slot: usize| unsafe { core::ptr::read(frame.add(slot)) };
    let frame_words = Frame { args: [word(0), word(1), word(2), word(3)], lr: word(7), stack: word(5) + 8 };
    #[cfg(guard_s2_progress)]
    if crate::symbol_is(index as usize, "xm1_c1_guard_fifo_control") {
        use xm1_trace_wire::display_progress::*;
        unsafe { core::ptr::write_volatile((ALIAS | (BASE + GUARD_LAST_RESIDUE)) as *mut u32, word(1)); }
    }
    #[cfg(guard_rtb4)]
    {
        let mut trace = rtb4_trace::Trace::begin(index as usize, frame_words.args);
        let status = refuse_at(index as usize, &frame_words, &mut Guest, &mut trace);
        trace.finish(status);
        status
    }
    #[cfg(not(guard_rtb4))]
    refuse_at(index as usize, &frame_words, &mut Guest, &mut Trace)
}

// The `guard_fifo_forced` control (`-c1-fifo-forced`, never ships): the FIFO-control trampoline
// above with the local's bit 16 set first, so every store at 0x64c5e4 takes the masked path. Kept
// below every panic site so the shipping link's panic locations do not move.
#[cfg(all(not(guard_issuers_only), guard_fifo_forced))]
const _: () = assert!(symbol_is(19, "xm1_c1_guard_fifo_control"));
#[cfg(all(not(guard_issuers_only), guard_fifo_forced))]
core::arch::global_asm!(
    ".section .text.xm1_c1_guards,\"ax\",%progbits",
    ".arm",
    ".global xm1_c1_guard_fifo_control",
    ".type xm1_c1_guard_fifo_control,%function",
    ".p2align 2",
    "xm1_c1_guard_fifo_control:",
    "orr r1, r1, #0x10000",
    "lsrs r12, r1, #16",
    "orreq r3, r3, r1",
    "ldreq pc, 3f",
    "push {{r4, r5}}",
    "mrs r4, cpsr",
    "cpsid if",
    "mov r5, sp",
    "mrc p14, 0, r12, c2, c0, 0",
    "sub r12, r12, #0x4000",
    "cmp r12, #3",
    "ldreq r12, 1f",
    "ldrne r12, 2f",
    "mov sp, r12",
    "push {{r4, r5, r12, lr}}",
    "push {{r0, r1, r2, r3}}",
    "mov r0, #19",
    "mov r1, sp",
    "bl xm1_c1_guard_refuse",
    "mov r3, r0",
    "ldr r0, [sp]",
    "ldr r2, [sp, #8]",
    "add sp, sp, #16",
    "pop {{r4, r5, r12, lr}}",
    "mov sp, r5",
    "msr cpsr_c, r4",
    "pop {{r4, r5}}",
    "ldr pc, 3f",
    "1: .word XM1_C1_GUARD_STACKS + {stack}",
    "2: .word XM1_C1_GUARD_STACKS + 2 * {stack}",
    "3: .word 0x0064c5e4",
    ".size xm1_c1_guard_fifo_control, . - xm1_c1_guard_fifo_control",
    stack = const GUARD_STACK_BYTES,
);
