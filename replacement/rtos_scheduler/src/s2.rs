#![no_std]
//! The owned dispatcher (S2) in place at loader A's or B's stock extents. Feature `k10` is K10's build: the
//! same bodies, with the branches out of each dispatch route going through a counting stub outside the loader, which
//! increments one `xm1_trace_wire::dispatch_progress` counter and, on a switch, stores `LAST`, then takes the stock
//! route's branch. The doorbell masks IRQ before its call.

use core::arch::global_asm;

#[cfg(feature = "domain-a")]
global_asm!(
    ".equ S2_RUNNING, 0x40054760",
    ".equ S2_CONTEXT, 0x400545a4",
    ".equ S2_SELECTED, 0x40054768",
    ".equ S2_ENABLED, 0x40054764",
    ".equ S2_RESCHEDULE, 0x400546d8",
    ".equ S2_IDLE, 0xa0000",
    ".equ S2_IRQ_TAG, 0x11",
);
#[cfg(feature = "domain-b")]
global_asm!(
    ".equ S2_RUNNING, 0x400e4720",
    ".equ S2_CONTEXT, 0x400e4564",
    ".equ S2_SELECTED, 0x400e4728",
    ".equ S2_ENABLED, 0x400e4724",
    ".equ S2_RESCHEDULE, 0x400e4698",
    ".equ S2_IDLE, 0x130000",
    ".equ S2_IRQ_TAG, 0x12",
);

// The route branches, the first entry's jump and the FPEXC clear, without K10's stubs.
#[cfg(not(feature = "k10"))]
global_asm!(
    r#"
    .macro s2_save_discard
    beq xm1_rtos_scheduler_select
    .endm
    .macro s2_save_switch
    b xm1_rtos_scheduler_select
    .endm
    .macro s2_null
    beq xm1_rtos_scheduler_null_select
    .endm
    .macro s2_null_unlock
    bl xm1_rtos_scheduler_s2_global_unlock
    .endm
    .macro s2_first_entry_jump
    ldr pc, [r2, #8]
    .endm
    .macro s2_irq_disabled
    beq xm1_rtos_scheduler_irq_tail
    .endm
    .macro s2_irq_discard
    beq xm1_rtos_scheduler_select
    .endm
    .macro s2_irq_same
    beq xm1_rtos_scheduler_irq_tail
    .endm
    .macro s2_irq_switch
    b xm1_rtos_scheduler_select
    .endm
"#
);

#[cfg(feature = "k10")]
global_asm!(
    r#"
    .macro s2_save_discard
    beq xm1_k10_save_discard
    .endm
    .macro s2_save_switch
    b xm1_k10_save_switch
    .endm
    .macro s2_null
    beq xm1_k10_null
    .endm
    .macro s2_null_unlock
    bl xm1_k10_null_unlock
    .endm
    .macro s2_first_entry_jump
    b xm1_k10_first_entry
    .endm
    .macro s2_irq_disabled
    beq xm1_k10_irq_disabled
    .endm
    .macro s2_irq_discard
    beq xm1_k10_irq_discard
    .endm
    .macro s2_irq_same
    beq xm1_k10_irq_same
    .endm
    .macro s2_irq_switch
    b xm1_k10_irq_switch
    .endm
"#
);

#[cfg(not(feature = "no-fpexc-clear-control"))]
global_asm!(
    r#"
    .macro s2_fpexc_clear
    mrc p15, 0, r3, c1, c0, 2
    tst r3, #0xf00000
    beq 5f
    mov r3, #0
    vmsr fpexc, r3
5:
    .endm
"#
);

// The control's select leaves FPEXC as the previous task left it, at the same length. Expected on a full-system run:
// a task inherits the previous task's enabled VFP, so each task's lazy-VFP trap count (`0x40100` hits by TPIDRURW)
// falls below the twin's, and the owner word `0x4dad4` changes less often.
#[cfg(feature = "no-fpexc-clear-control")]
global_asm!(
    r#"
    .macro s2_fpexc_clear
    .rept 5
    nop
    .endr
    .endm
"#
);

global_asm!(
    r#"
    .arm
    .fpu vfpv3
    .macro entry name
    .global xm1_rtos_scheduler_\name
    .type xm1_rtos_scheduler_\name, %function
xm1_rtos_scheduler_\name:
    .endm
    .macro endentry name
    .size xm1_rtos_scheduler_\name, . - xm1_rtos_scheduler_\name
    .endm

    .section .text.s2_save, "ax", %progbits
    entry save
    push {{r4-r11, lr}}
    ldr r0, xm1_rtos_scheduler_pool
    ldr r1, [r0]
    .global xm1_rtos_scheduler_save_discarded_read
xm1_rtos_scheduler_save_discarded_read:
    ldr r3, [r1, #0x30]
    cmp r3, #1
    s2_save_discard
    str sp, [r1, #0x18]
    add r2, pc, #4
    str r2, [r1, #0x1c]
    s2_save_switch
    endentry save

    .section .text.s2_resume, "ax", %progbits
    entry resume
    pop {{r4-r11, lr}}
    ldrb r0, [r1, #0xe]
    tst r0, #4
    beq 1f
    ldr r0, [r1, #0x10]
    tst r0, r0
    bne xm1_rtos_scheduler_s2_deliver_exception
1:  mov pc, lr
    endentry resume

    .section .text.s2_select, "ax", %progbits
    entry no_save
    ldr r6, xm1_rtos_scheduler_pool + 4
    mov r3, #0
    str r3, [r6]
    mrs r0, cpsr
    and r0, r0, #0x40
    orr r0, r0, #0x93
    msr cpsr_fc, r0
    endentry no_save
    entry select
    ldr r0, xm1_rtos_scheduler_pool + 8
    .global xm1_rtos_scheduler_selected_read
xm1_rtos_scheduler_selected_read:
    ldr r1, [r0]
    str r1, [r0, #-8]
    cmp r1, #0
    s2_null
    ldr r2, [r1, #8]
    ldr r2, [r2, #0x20]
    mcr p15, 0, r2, c13, c0, 2
    s2_fpexc_clear
    ldr sp, [r1, #0x18]
    ldr pc, [r1, #0x1c]
    .global xm1_rtos_scheduler_null_select
xm1_rtos_scheduler_null_select:
    ldr r6, xm1_rtos_scheduler_pool + 4
    mov r3, #1
    str r3, [r6]
    mov sp, #S2_IDLE
    cpsie i
    .global xm1_rtos_scheduler_null_window
xm1_rtos_scheduler_null_window:
    isb
    cpsid i
    movw r0, #0x804
    movt r0, #0x400c
    ldr r1, [r0]
    cmp r1, #S2_IRQ_TAG
    bne 3f
    dmb sy
    s2_null_unlock
3:  mov r3, #0
    str r3, [r6]
    b xm1_rtos_scheduler_select
    endentry select

    .section .text.s2_first_entry, "ax", %progbits
    entry first_entry
    mov r1, #0x53
    mrs r2, cpsr
    and r2, r2, #0x40
    orr r1, r1, r2
    msr cpsr_fc, r1
    ldr lr, xm1_rtos_scheduler_pool + 12
    ldr r0, xm1_rtos_scheduler_pool
    ldr r1, [r0]
    mov r2, #0
    str r2, [r1, #0x30]
    ldr r2, [r1, #8]
    ldr r0, [r2, #4]
    s2_first_entry_jump
    endentry first_entry

    .section .text.s2_irq_return, "ax", %progbits
    entry irq_return
    ldr r2, xm1_rtos_scheduler_pool
    @ RUNNING, ENABLED, SELECTED
    ldm r2, {{r1, r3}}
    cmp r3, #0
    s2_irq_disabled
    .global xm1_rtos_scheduler_irq_discarded_read
xm1_rtos_scheduler_irq_discarded_read:
    ldr r0, [r1, #0x30]
    cmp r0, #1
    s2_irq_discard
    .global xm1_rtos_scheduler_irq_selected_read
xm1_rtos_scheduler_irq_selected_read:
    ldr r0, [r2, #8]
    cmp r0, r1
    s2_irq_same
    @ The other core's terminate may land after the first read.
    ldr r0, [r1, #0x30]
    cmp r0, #1
    s2_irq_discard
    push {{r4-r11}}
    str sp, [r1, #0x18]
    adr r0, xm1_rtos_scheduler_irq_resume
    str r0, [r1, #0x1c]
    s2_irq_switch
    endentry irq_return

    .section .text.s2_irq_resume, "ax", %progbits
    entry irq_resume
    pop {{r4-r11}}
    endentry irq_resume
    entry irq_tail
    ldrb r0, [r1, #0xe]
    tst r0, #4
    beq 4f
    ldr r0, [r1, #0x10]
    tst r0, r0
    blne xm1_rtos_scheduler_s2_deliver_exception
4:  pop {{r0}}
    mrs r2, cpsr
    and r2, r2, #0x40
    @ A returns clear, as after a stock SPSR_fc write; F stays the core's own.
    bic r0, r0, #0x140
    orr r0, r0, r2
    .global xm1_rtos_scheduler_exception_return_stop
xm1_rtos_scheduler_exception_return_stop:
    msr spsr_fsxc, r0
    ldm sp!, {{r0-r3, r12, lr, pc}}^
    endentry irq_tail

    .section .rodata.s2_pool, "a", %progbits
    .global xm1_rtos_scheduler_pool
xm1_rtos_scheduler_pool:
    .word S2_RUNNING, S2_CONTEXT, S2_SELECTED
    .word xm1_rtos_scheduler_s2_exit_task, S2_ENABLED
"#
);

#[cfg(not(feature = "k10"))]
global_asm!(
    r#"
    .section .text.s2_doorbell, "ax", %progbits
    entry doorbell
    push {{r11, lr}}
    add r11, sp, #4
    mov r0, #120
    bl xm1_rtos_scheduler_s2_clear_irq
    movw r3, #:lower16:S2_RESCHEDULE
    movt r3, #:upper16:S2_RESCHEDULE
    mov r2, #1
    str r2, [r3]
    pop {{r11, pc}}
    endentry doorbell
"#
);

// K10's doorbell masks IRQ before its one call; the stub sets the dispatch request and returns.
#[cfg(feature = "k10")]
global_asm!(
    r#"
    .section .text.s2_doorbell, "ax", %progbits
    entry doorbell
    push {{r11, lr}}
    add r11, sp, #4
    cpsid i
    mov r0, #120
    bl xm1_rtos_scheduler_s2_clear_irq
    b xm1_k10_doorbell
    endentry doorbell
"#
);

#[cfg(feature = "k10")]
use xm1_trace_wire::dispatch_progress as page;

#[cfg(feature = "k10")]
#[allow(dead_code, unused_attributes)]
#[path = "../../rtos_layout/src/lib.rs"]
mod xm1_layout;

#[cfg(all(feature = "k10", feature = "domain-a"))]
const DOMAIN: xm1_layout::Domain = xm1_layout::Domain::A;
#[cfg(all(feature = "k10", feature = "domain-b"))]
const DOMAIN: xm1_layout::Domain = xm1_layout::Domain::B;
#[cfg(all(feature = "k10", feature = "domain-a"))]
const PAGE: u32 = page::ALIAS | page::BASE;
#[cfg(all(feature = "k10", feature = "domain-b"))]
const PAGE: u32 = page::ALIAS | xm1_trace_wire::domain_b_progress::DISPATCH;

#[cfg(feature = "k10")]
global_asm!(
    ".equ K10_PAGE, {page}",
    ".equ K10_LAST, {last}",
    ".equ K10_CONTROL, {control}",
    ".equ K10_COUNTS, {counts}",
    ".equ K10_REQUEST, {request}",
    page = const PAGE,
    last = const page::LAST,
    control = const page::CONTROL,
    counts = const page::COUNTS,
    request = const DOMAIN.words().reschedule.0,
);

#[cfg(all(feature = "k10", not(any(feature = "skip-dispatch-request-control", feature = "mutant-skip-dispatch-request"))))]
global_asm!(
    r#"
    .macro k10_irq_switch_control
    .endm
"#
);

// The control returns to the interrupted task instead of making the `K10_SKIP_AT`-th switch an IRQ exit would make,
// counting each such switch in `CONTROL`. The task's saved SP and resume word stay written until its next switch.
#[cfg(feature = "skip-dispatch-request-control")]
global_asm!(
    r#"
    .equ K10_SKIP_AT, 1000
    .macro k10_irq_switch_control
    movw r3, #:lower16:K10_PAGE
    movt r3, #:upper16:K10_PAGE
    ldr r2, [r3, #K10_CONTROL]
    add r2, r2, #1
    str r2, [r3, #K10_CONTROL]
    cmp r2, #K10_SKIP_AT
    beq xm1_rtos_scheduler_irq_resume
    .endm
"#
);

// The mutant returns to the interrupted task instead of every switch an IRQ exit would make.
#[cfg(feature = "mutant-skip-dispatch-request")]
global_asm!(
    r#"
    .macro k10_irq_switch_control
    b xm1_rtos_scheduler_irq_resume
    .endm
"#
);

// The stubs, one per route, counting in `COUNTERS` order. `LAST` is the left task's record with its top byte, 0x40,
// replaced by the route's reason.
#[cfg(feature = "k10")]
global_asm!(
    r#"
    .macro k10_stub name
    .global xm1_k10_\name
    .type xm1_k10_\name, %function
xm1_k10_\name:
    .endm
    .macro k10_count base, scratch, index
    movw \base, #:lower16:K10_PAGE
    movt \base, #:upper16:K10_PAGE
    ldr \scratch, [\base, #K10_COUNTS + 4 * \index]
    add \scratch, \scratch, #1
    str \scratch, [\base, #K10_COUNTS + 4 * \index]
    .endm
    .macro k10_last base, scratch, task, reason
    eor \scratch, \task, #((0x40 ^ \reason) << 24)
    str \scratch, [\base, #K10_LAST]
    .endm

    .section .text.k10_bank, "ax", %progbits
    k10_stub save_switch
    k10_count r3, r2, 0
    k10_last r3, r2, r1, 1
    b xm1_rtos_scheduler_select
    k10_stub save_discard
    k10_count r3, r2, 1
    k10_last r3, r2, r1, 2
    b xm1_rtos_scheduler_select
    k10_stub irq_switch
    k10_irq_switch_control
    k10_count r3, r2, 2
    k10_last r3, r2, r1, 3
    b xm1_rtos_scheduler_select
    k10_stub irq_discard
    k10_count r3, r2, 3
    k10_last r3, r2, r1, 4
    b xm1_rtos_scheduler_select
    k10_stub irq_same
    k10_count r3, r2, 4
    b xm1_rtos_scheduler_irq_tail
    k10_stub irq_disabled
    k10_count r3, r2, 5
    b xm1_rtos_scheduler_irq_tail
    k10_stub doorbell
    movw r3, #:lower16:K10_REQUEST
    movt r3, #:upper16:K10_REQUEST
    mov r2, #1
    str r2, [r3]
    k10_count r3, r2, 6
    pop {{r11, pc}}
    k10_stub first_entry
    k10_count r3, r1, 7
    ldr pc, [r2, #8]
    k10_stub null
    k10_count r3, r2, 8
    b xm1_rtos_scheduler_null_select
    k10_stub null_unlock
    k10_count r3, r2, 9
    b xm1_rtos_scheduler_s2_global_unlock
"#
);

#[cfg(all(not(feature = "component"), not(feature = "k10")))]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {}
}

#[cfg(feature = "k10")]
xm1_witness_panic::panic_handler!(xm1_witness_panic::Unit::K10Dispatcher);
