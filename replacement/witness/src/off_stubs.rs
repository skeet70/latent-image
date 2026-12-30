//! The entries of the switch-off path at fixed addresses (`witness-off.ld`). With no class armed and the path unclaimed, core
//! 0's fault and tick entries end in the parent's own targets, whose branches the stage writes at the two tails, and the
//! others return. Otherwise they do not return and take the lamp code's stack of their core.

use core::arch::global_asm;

use super::{Hardware, FORM};
use crate::bus::{Bus, TICK_CELL};
use crate::off::{self, Cause};
use xm1_trace_wire::switch_off_progress as state;

const _: () = assert!(state::ARMED == 0 && state::CLASSES == 5 && state::CLAIM == 0x14);

/// The cause core 0's tick switches off for, 0 for none.
#[no_mangle]
extern "C" fn xm1_off_check() -> u32 {
    off::tick(&mut Hardware { entry_sp: 0 }, FORM).map_or(0, |cause| cause as u32)
}

#[no_mangle]
extern "C" fn xm1_switch_off(core: u32, cause: u32, detail: u32) -> ! {
    let bus = &mut Hardware { entry_sp: 0 };
    let detail = if cause == Cause::Fault as u32 || cause == Cause::Panic as u32 {
        detail
    } else {
        bus.load32(TICK_CELL)
    };
    let running = off::switch_off(bus, core, cause, detail);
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
    cpsid if
    go 1, {stopped}, __off_core1_stack_top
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
    frame_pc = const crate::fault::FRAME_PC,
    fault = const Cause::Fault as u32,
    panic = const Cause::Panic as u32,
    test = const Cause::Test as u32,
    stopped = const Cause::Core0Stopped as u32,
);
