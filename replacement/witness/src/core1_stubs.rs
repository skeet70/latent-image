//! Core 1's entries: the tick leaf's, W2's, and the bounded waits' stubs, which work as `spin_stubs.rs`'s do. The stubs
//! differ in what they keep: r3 also holds the tick cell's low half, as read when the wait began, in bits 8..24. Bit 31
//! marks a site's second loop head: the vector's claim, and K9's acquire in place of stock's.
//!
//! The gate at `0x4b500` sends core 1's ticks to `xm1_core1_tick`. The gate at `0x4b448` and domain B's dispatcher at
//! `0xd0cf4` send core 1's exceptions to `xm1_core1_fault` with the class in r5 and domain B's record complete.
//!
//! Core 0's tick hook `0x40b58` enters `xm1_core0_watch`, which goes on to core 0's leaf with r0 and sp as the hook had them.

use core::arch::global_asm;

use super::{core1 as on_core1, Hardware, FORM};
use crate::bus::{GLOBAL_LOCK, TICK_CELL, TIMER_COUNT};
use crate::core1::{self, Site, Wait, EXPIRY_WRAPS};
use crate::fault;
use crate::page::{core1 as block, wait, watch as watch_page};
use crate::watch;
use xm1_trace_wire::witness_progress;

#[no_mangle]
extern "C" fn xm1_core1_expired(lock: u32, held: u32, caller: u32, state: u32) {
    let site = match (state >> 24 & 0x7f, on_core1()) {
        (0, _) => Site::IrqVector,
        (_, true) => Site::LockAcquire,
        (_, false) => Site::LockAcquireCore0,
    };
    core1::expired(&mut Hardware { entry_sp: 0 }, FORM, Wait { site, lock, caller }, state >> 8 & 0xffff, held);
}

#[no_mangle]
extern "C" fn xm1_core1_leaf(entry_sp: u32) {
    core1::tick(&mut Hardware { entry_sp }, FORM);
}

#[no_mangle]
extern "C" fn xm1_core0_behind() -> bool {
    watch::behind(&mut Hardware { entry_sp: 0 }, FORM)
}

#[no_mangle]
extern "C" fn xm1_core1_w2(class: u32) {
    let frame = FORM.record_b + 4;
    if fault::fault(&mut Hardware { entry_sp: 0 }, FORM, class, frame, true, true) == fault::Outcome::Park {
        loop {
            unsafe { core::arch::asm!("", options(nomem, nostack, preserves_flags)) };
        }
    }
}

global_asm!(
    r#"
    .equ LOCK, {lock}
    .equ TIMER, {timer}
    .equ TICK, {tick}
    .equ WAITS, {waits}
    .macro site name, value, to
    .global xm1_core1_wait_\name
    .type xm1_core1_wait_\name, %function
xm1_core1_wait_\name:
    mov r3, #\value
    b \to
    .endm

    .pushsection .text.xm1_core1_entries, "ax", %progbits
    .arm
    .global xm1_core1_tick
    .type xm1_core1_tick, %function
xm1_core1_tick:
    mov r0, sp
    bl xm1_core1_leaf
    pop {{r11, pc}}
    .size xm1_core1_tick, . - xm1_core1_tick

    .global xm1_core1_fault
    .type xm1_core1_fault, %function
xm1_core1_fault:
    push {{r0, r1, r12, lr}}
    mov r0, r5
    bl xm1_core1_w2
    cpsid if
    b .
    .size xm1_core1_fault, . - xm1_core1_fault

    site vector, 0, 1f
    site vector_claim, 0x80000000, 1f
    site acquire, 0x01000000, 2f
    site owned_acquire, 0x81000000, 2f

    @ r0 is the core index, and the callback's r11 and lr are on the stack.
    .global xm1_core0_watch
    .type xm1_core0_watch, %function
xm1_core0_watch:
    cmp r0, #0
    popne {{r11, pc}}
    movw r3, #:lower16:{block}
    movt r3, #:upper16:{block}
    movw r2, #:lower16:TICK
    movt r2, #:upper16:TICK
    ldr r1, [r3, #{seen}]
    ldr r2, [r2]
    ldr r3, [r3, #{limit}]
    sub r1, r2, r1
    cmp r1, r3
    ble xm1_core0_leaf
    bl xm1_core0_behind
    cmp r0, #0
    popne {{r11, pc}}
    b xm1_core0_leaf
    .size xm1_core0_watch, . - xm1_core0_watch

1:  movw r0, #:lower16:LOCK
    movt r0, #:upper16:LOCK
2:  movw r12, #:lower16:TICK
    movt r12, #:upper16:TICK
    ldr r12, [r12]
    bfi r3, r12, #8, #16
    mov r1, #0
3:  movw r2, #:lower16:TIMER
    movt r2, #:upper16:TIMER
    ldr r2, [r2]
4:  ldr r12, [r0]
    cmp r12, #0
    beq 6f
    mov r1, r12
    movw r12, #:lower16:TIMER
    movt r12, #:upper16:TIMER
    ldr r12, [r12]
    @ Until the tick starts the count runs through 32 bits at 187.5 kHz. A wrap is then 2,048 counts, 10.9 ms.
    cmp r12, #0x10000
    ubfxhs r12, r12, #0, #11
    cmp r12, r2
    mov r2, r12
    bhs 4b
    add r3, r3, #1
    and r12, r3, #0xff
    cmp r12, #{expiry}
    bne 4b
    bic r3, r3, #0xff
    mrc p14, 0, r12, c2, c0, 0
    movw r2, #0x4003
    cmp r12, r2
    movwne r12, #:lower16:__core1_stack_top
    movtne r12, #:upper16:__core1_stack_top
    movweq r12, #:lower16:__spin_core0_stack_top
    movteq r12, #:upper16:__spin_core0_stack_top
    str sp, [r12, #-4]!
    stmdb r12!, {{r0, r3, lr}}
    mov sp, r12
    mov r2, lr
    bl xm1_core1_expired
    ldm sp, {{r0, r3, lr}}
    ldr sp, [sp, #12]
    b 2b
6:  ubfx r2, r3, #24, #7
    movw r12, #:lower16:WAITS
    movt r12, #:upper16:WAITS
    add r12, r12, r2, lsl #2
    bfi r1, r3, #{wraps_shift}, #8
    ldr r2, [r12]
    lsr r2, r2, #{wraps_shift}
    cmp r2, r1, lsr #{wraps_shift}
    strlo r1, [r12]
    lsrs r12, r3, #24
    beq xm1_core1_head_vector
    cmp r12, #1
    beq xm1_core1_head_acquire
    cmp r12, #0x81
    beq xm1_core1_head_owned_acquire
    b xm1_core1_head_vector_claim
    .size xm1_core1_wait_owned_acquire, . - xm1_core1_wait_owned_acquire
    .popsection

    .pushsection .text.xm1_core1_site_vector_core0, "ax", %progbits
    bne xm1_core1_wait_vector
    .popsection
    .pushsection .text.xm1_core1_site_vector, "ax", %progbits
    bne xm1_core1_wait_vector
    .popsection
    .pushsection .text.xm1_core1_site_vector_claim, "ax", %progbits
    bne xm1_core1_wait_vector_claim
    .popsection
    .pushsection .text.xm1_core1_site_acquire, "ax", %progbits
    bne xm1_core1_wait_acquire
    .popsection
    .pushsection .text.xm1_core1_site_watch, "ax", %progbits
    b xm1_core0_watch
    .popsection
    .pushsection .text.xm1_core1_site_tick, "ax", %progbits
    b xm1_core1_tick
    .popsection
    .pushsection .text.xm1_core1_site_gate, "ax", %progbits
    b xm1_core1_fault
    .popsection
    .pushsection .text.xm1_core1_site_dispatcher, "ax", %progbits
    b xm1_core1_fault
    .popsection
"#,
    lock = const GLOBAL_LOCK,
    timer = const TIMER_COUNT,
    tick = const TICK_CELL,
    waits = const (witness_progress::ALIAS + witness_progress::CORE1 + block::LONGEST_WAITS),
    wraps_shift = const wait::WRAPS_SHIFT,
    expiry = const EXPIRY_WRAPS,
    block = const (witness_progress::ALIAS + witness_progress::CORE1),
    seen = const block::SEEN_TICK,
    limit = const watch_page::LIMIT,
);
