//! The entries of the switch-off path at fixed addresses (`witness-off.ld`). With no class armed and the path unclaimed, core
//! 0's fault and tick entries end in the parent's own targets, whose branches the stage writes at the two tails, and the
//! others return. Otherwise they do not return and take the lamp code's stack of their core.

use core::arch::global_asm;

use super::{Hardware, FORM};
use crate::bus::{Bus, TICK_CELL};
use crate::off::{self, Cause};
use xm1_trace_wire::switch_off_progress as state;

const _: () = assert!(state::ARMED == 0 && state::CLASSES == 5 && state::CLAIM == 0x14);

/// Core 1's limits while a class is armed, in ticks of core 0 and in 10 ms wraps of a wait.
const LEAF_TICKS: u32 = 5;
const WAIT_WRAPS: u32 = 6;
/// Core 1's leaf keeps no gap that begins before this tick of core 0, however long it lasts.
const START_TICKS: u32 = 64;

/// The cause core 0's tick switches off for, 0 for none.
#[no_mangle]
#[link_section = ".text.xm1_off_ticks"]
extern "C" fn xm1_off_check() -> u32 {
    off::tick(&mut Hardware { entry_sp: 0 }, FORM).map_or(0, |cause| cause as u32)
}

/// `xm1_witness_limits::STAGED_AT`, where `witness-off.ld` keeps it.
#[used]
#[no_mangle]
#[link_section = ".rodata.xm1_off_limits"]
static XM1_OFF_LIMITS: [u32; 5] = xm1_witness_limits::STAGED;

#[no_mangle]
extern "C" fn xm1_switch_off(core: u32, cause: u32, detail: u32) -> ! {
    let bus = &mut Hardware { entry_sp: 0 };
    let detail = if cause == Cause::Fault as u32 || cause == Cause::Panic as u32 {
        detail
    } else {
        bus.load32(TICK_CELL)
    };
    let running = if cause == Cause::StillPowered as u32 {
        off::announce(bus, FORM);
        true
    } else {
        off::switch_off(bus, core, cause, detail)
    };
    loop {
        if running {
            off::blink(bus, FORM, core);
        }
    }
}

global_asm!(
    r#"
    .equ STATE_LOW, {state} & 0xffff
    .equ STATE_HIGH, {state} >> 16

    @ Z set when no class is armed and the path is unclaimed. Leaves r2, r3 and r12 changed.
    .macro idle
    movw r2, #STATE_LOW
    movt r2, #STATE_HIGH
    ldr r3, [r2]
    ldr r12, [r2, #4]
    orr r3, r3, r12
    ldr r12, [r2, #8]
    orr r3, r3, r12
    ldr r12, [r2, #12]
    orr r3, r3, r12
    ldr r12, [r2, #16]
    orr r3, r3, r12
    ldr r12, [r2, #20]
    orrs r3, r3, r12
    .endm

    .macro go core, cause, stack
    mov r0, #\core
    mov r1, #\cause
    ldr sp, =\stack
    b xm1_switch_off
    .endm

    .pushsection .text.xm1_off_entries, "ax", %progbits
    .arm
    .global xm1_off_fault
    .type xm1_off_fault, %function
xm1_off_fault:
    b 1f
    .global xm1_off_tick
    .type xm1_off_tick, %function
xm1_off_tick:
    b 2f
    .global xm1_off_panic
    .type xm1_off_panic, %function
xm1_off_panic:
    b 3f
    .global xm1_off_test
    .type xm1_off_test, %function
xm1_off_test:
    b 4f
    .global xm1_off_core0_stopped
    .type xm1_off_core0_stopped, %function
xm1_off_core0_stopped:
    b 5f

    @ r0 the class, r1 the vector's frame.
1:  idle
    beq xm1_off_fault_tail
    cpsid if
    ldr r2, [r1, #{frame_pc}]
    go 0, {fault}, __off_core0_stack_top

    @ r0 the leaf's argument, kept with lr for it.
2:  push {{r0, lr}}
    bl xm1_off_check
    movs r12, r0
    pop {{r0, lr}}
    beq xm1_off_tick_tail
    cpsid if
    mov r1, r12
    mov r0, #0
    ldr sp, =__off_core0_stack_top
    b xm1_switch_off

    @ r0 the panic's address.
3:  idle
    bxeq lr
    cpsid if
    mov r2, r0
    go 0, {panic}, __off_core0_stack_top

4:  cpsid if
    go 0, {test}, __off_core0_stack_top

5:  idle
    bxeq lr
    .global xm1_off_core0_stopped_armed
xm1_off_core0_stopped_armed:
    cpsid if
    go 1, {stopped}, __off_core1_stack_top
    .ltorg
    .popsection

    @ For an image whose core 1 has its own witness: core 0's tick before the watch, with r0 0 on an outermost tick.
    .pushsection .text.xm1_off_core1, "ax", %progbits
    .global xm1_off_watched_tick
    .type xm1_off_watched_tick, %function
xm1_off_watched_tick:
    cmp r0, #0
    beq xm1_off_tick
    b __off_watch

    @ Core 1's leaf in place of `cmp r2, #200`: r2 the ticks core 0 has stood still. r0 to r3, r12 and lr are free.
    .global xm1_off_core1_leaf
    .type xm1_off_core1_leaf, %function
xm1_off_core1_leaf:
    b 4f
3:  blo 1f
    mov r0, r2
    bl xm1_off_core0_stopped
    mov r2, r0
1:  cmp r2, #200
    b __off_leaf_back

    @ The wait loop both cores share, in place of `cmp r12, #200`: r12 the wraps so far, `r3 & 255`. All else is live and an
    @ interrupt may reach this again, so the state is read through r12 alone.
    .global xm1_off_core1_wait
    .type xm1_off_core1_wait, %function
xm1_off_core1_wait:
    cmp r12, #{wait_wraps}
    blo 1f
    mrc p14, 0, r12, c2, c0, 0
    eor r12, r12, #0x4000
    cmp r12, #3
    beq 2f
    .irp word, 0, 4, 8, 12, 16, 20
    ldr r12, ={state}
    ldr r12, [r12, #\word]
    cmp r12, #0
    bne xm1_off_core0_stopped_armed
    .endr
2:  and r12, r3, #255
1:  cmp r12, #200
    b __off_wait_back

    @ The leaf's, here since the wait's address is fixed.
4:  ldr r0, ={gap}
    ldr r1, [r0]
    cmp r2, r1
    bls 5f
    ldr r1, ={tick}
    ldr r1, [r1]
    cmp r1, #{start_ticks}
    strhs r2, [r0]
    strhs r1, [r0, #{gap_tick} - {gap}]
5:  cmp r2, #{leaf_ticks}
    b 3b
    .ltorg
    .popsection

    .pushsection .text.xm1_off_tails, "ax", %progbits
    .global xm1_off_fault_tail
xm1_off_fault_tail:
    udf #0
    .global xm1_off_tick_tail
xm1_off_tick_tail:
    udf #0
    .popsection
"#,
    state = const (state::ALIAS | state::BASE),
    gap = const (state::ALIAS | state::LONGEST_GAP),
    gap_tick = const (state::ALIAS | state::LONGEST_GAP_TICK),
    tick = const TICK_CELL,
    start_ticks = const START_TICKS,
    frame_pc = const crate::fault::FRAME_PC,
    fault = const Cause::Fault as u32,
    panic = const Cause::Panic as u32,
    test = const Cause::Test as u32,
    stopped = const Cause::Core0Stopped as u32,
    leaf_ticks = const LEAF_TICKS,
    wait_wraps = const WAIT_WRAPS,
);
