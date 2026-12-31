//! The bounded waits. Each site's back-edge branches to its stub in place of the stock loop head; the stub waits with
//! plain loads until the lock word reads 0 and branches to that head, so stock's own instructions take the lock. The
//! entries sit at fixed offsets from the bank's start (`witness-spin.ld`).
//!
//! The wait uses r0 to r3 and r12 and no stack: r0 the lock word's address, r1 the word as last seen held, r2 the timer
//! count, r3 the wraps in bits 0..8 and the site in bits 24..31. Bit 31 marks the vector's second back-edge, whose loop
//! head differs. The acquire site keeps r0 and lr for its loop head.
//!
//! `vector-wait.S` patches this code at fixed addresses.

use core::arch::global_asm;

use super::{Hardware, FORM};
use crate::bus::{GLOBAL_LOCK, TICK_CELL, TIMER_COUNT, TIMER_RELOAD};
use crate::page::{core0, core1, wait};
use crate::spin::{self, Site, Wait, EXPIRY_WRAPS};
use xm1_trace_wire::witness_progress;
use xm1_witness_panic::Unit;

/// Before the tick start the count runs over 32 bits, afterwards below its reload.
const TIMER_BITS: u32 = 15;
const _: () = assert!(TIMER_RELOAD < 1 << TIMER_BITS);

const CORE1: u32 = witness_progress::ALIAS | witness_progress::CORE1;

const _: () = assert!(Site::IrqVector.unit() == Unit::WaitIrqVector as u32);
const _: () = assert!(Site::CriticalPair.unit() == Unit::WaitCriticalPair as u32);
const _: () = assert!(Site::SchedulerAcquire.unit() == Unit::WaitSchedulerAcquire as u32);

#[no_mangle]
extern "C" fn xm1_spin_blink(lock: u32, held: u32, caller: u32, site: u32) -> u32 {
    let site = match site {
        0 => Site::IrqVector,
        1 => Site::CriticalPair,
        _ => Site::SchedulerAcquire,
    };
    spin::blink(&mut Hardware { entry_sp: 0 }, FORM, Wait { site, lock, caller }, held)
}

global_asm!(
    r#"
    .equ LOCK, {lock}
    .if {started}
    .equ TIMER_BELOW, {timer_below}
    .else
    .equ TIMER, {timer}
    .endif
    .equ WAITS, {waits}
    .equ EXPIRED, {expired}
    .macro site name, value, to
    .global xm1_spin_\name
    .type xm1_spin_\name, %function
xm1_spin_\name:
    mov r3, #\value
    b \to
    .endm

    .pushsection .text.xm1_spin_stubs, "ax", %progbits
    .arm
    site vector, 0, 1f
    site vector_claim, 0x80000000, 1f
    site critical, 0x01000000, 1f
    site acquire, 0x02000000, 2f
1:  movw r0, #:lower16:LOCK
    movt r0, #:upper16:LOCK
2:  mov r1, #0
3:
    .if {started}
    mvn r2, #TIMER_BELOW
    ldr r2, [r2, #1]
    ubfx r2, r2, #0, #{timer_bits}
    .else
    movw r2, #:lower16:TIMER
    movt r2, #:upper16:TIMER
    ldr r2, [r2]
    .endif
4:  ldr r12, [r0]
    cmp r12, #0
    beq 6f
    mov r1, r12
    .if {started}
    mvn r12, #TIMER_BELOW
    ldr r12, [r12, #1]
    ubfx r12, r12, #0, #{timer_bits}
    .else
    movw r12, #:lower16:TIMER
    movt r12, #:upper16:TIMER
    ldr r12, [r12]
    .endif
    cmp r12, r2
    mov r2, r12
    bhs 4b
    and r12, r3, #0xff
    cmp r12, #EXPIRED
    addlo r3, r3, #1
    cmp r12, #({expiry} - 1)
    bne 4b
    mrc p14, 0, r12, c2, c0, 0
    movw r2, #0x4003
    cmp r12, r2
    bne 3b
    movw r12, #:lower16:__spin_core0_stack_top
    movt r12, #:upper16:__spin_core0_stack_top
    str sp, [r12, #-4]!
    stmdb r12!, {{r0, r3, lr}}
    mov sp, r12
    mov r2, lr
    ubfx r3, r3, #24, #7
    bl xm1_spin_blink
    mov r1, r0
    ldm sp, {{r0, r3, lr}}
    ldr sp, [sp, #12]
    orr r3, r3, #EXPIRED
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
    beq xm1_spin_head_vector
    cmp r12, #1
    beq xm1_spin_head_critical
    cmp r12, #2
    beq xm1_spin_head_acquire
    b xm1_spin_head_vector_claim
    .size xm1_spin_acquire, . - xm1_spin_acquire
    .popsection

    .pushsection .text.xm1_spin_site_vector, "ax", %progbits
    bne xm1_spin_vector
    .popsection
    .pushsection .text.xm1_spin_site_vector_core0, "ax", %progbits
    bne xm1_spin_vector
    .popsection
    .pushsection .text.xm1_spin_site_vector_claim, "ax", %progbits
    bne xm1_spin_vector_claim
    .popsection
    .pushsection .text.xm1_spin_site_critical, "ax", %progbits
    bne xm1_spin_critical_gate
    .popsection

    .pushsection .text.xm1_spin_critical_gate, "ax", %progbits
    .global xm1_spin_critical_gate
    .type xm1_spin_critical_gate, %function
xm1_spin_critical_gate:
    mrc p14, 0, r1, c2, c0, 0
    movw r2, #0x4003
    cmp r1, r2
    bne xm1_spin_head_critical
    b xm1_spin_critical
    .size xm1_spin_critical_gate, . - xm1_spin_critical_gate
    .popsection
"#,
    lock = const GLOBAL_LOCK,
    started = const cfg!(xm1_witness_started) as u32,
    timer = const TIMER_COUNT,
    timer_below = const !(TIMER_COUNT - 1),
    timer_bits = const TIMER_BITS,
    waits = const (super::super::forms::k::CORE0 + core0::LONGEST_WAITS),
    expired = const wait::EXPIRED,
    wraps_shift = const wait::WRAPS_SHIFT,
    expiry = const EXPIRY_WRAPS,
);

// Core 1's armed step. Domain B's tick callback ends in `pop {r11, pc}` at `0xd0b58`; the hook sends it to a gate in
// loader A's fill, which returns for it until core 0 sets `ENTER`. The step's proof is that core 1 fetched it here and
// read `PROVEN_VALUE` from the literal beside it. Both end in the callback's own pop.
global_asm!(
    r#"
    .pushsection .text.xm1_witness_step_hook, "ax", %progbits
    .arm
    b xm1_witness_step_gate
    .popsection

    .pushsection .text.xm1_witness_step_gate, "ax", %progbits
    .global xm1_witness_step_gate
    .type xm1_witness_step_gate, %function
xm1_witness_step_gate:
    movw r0, #:lower16:{enter}
    movt r0, #:upper16:{enter}
    ldr r0, [r0]
    cmp r0, #1
    popne {{r11, pc}}
    b xm1_witness_step
    .size xm1_witness_step_gate, . - xm1_witness_step_gate
    .popsection

    .pushsection .text.xm1_witness_step, "ax", %progbits
    .global xm1_witness_step
    .type xm1_witness_step, %function
xm1_witness_step:
    movw r0, #:lower16:{tick}
    movt r0, #:upper16:{tick}
    ldr r0, [r0]
    movw r1, #:lower16:{block}
    movt r1, #:upper16:{block}
    str r0, [r1, #{seen}]
    ldr r0, 1f
    str r0, [r1, #{proven}]
    pop {{r11, pc}}
1:  .word {value}
    .size xm1_witness_step, . - xm1_witness_step
    .popsection
"#,
    enter = const (CORE1 + core1::ENTER),
    tick = const TICK_CELL,
    block = const CORE1,
    seen = const core1::SEEN_TICK,
    proven = const core1::PROVEN,
    value = const core1::PROVEN_VALUE,
);
