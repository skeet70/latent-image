//! The runtime-helper check's code. Task 28's entry branches to `xm1_check_media`, which runs core 0's rows and the Thumb
//! probe and continues at the owned media task. Both idle tasks enter at `xm1_check_idle`: core 1 runs its rows there from
//! loader A's retired fill, core 0 continues at once. Interrupts stay as they were, except in the probe.
//!
//! The runner calls no helper but through a row. It keeps its state in its stack frame, because the call under test may
//! change any register: r11 holds the frame's address and r10 its complement, and either restores a changed sp or r11.

use core::arch::global_asm;

use crate::bus::TICK_CELL;
use crate::check::{self, helpers, Row, Scratch, CORE0_ROWS, CORE1_ROWS, PATTERN, SCRATCH_BYTES, TEMPLATE};
use crate::forms::k::CHECK_BLOCKS;
use crate::page::check::{COUNT_SHIFT, DONE, JOURNAL, OBSERVED, PASS, START, STARTED, STATE, THUMB, THUMB_PASSED, THUMB_RAN};

/// What a runner is given; the assembly reads the words by offset.
#[repr(C)]
#[allow(dead_code)]
struct Plan {
    rows: *const Row,
    end: *const Row,
    block: u32,
    template: *const Scratch,
    /// `check::helpers` of the rows.
    helpers: [u32; 2],
}
unsafe impl Sync for Plan {}

#[link_section = ".rodata.check"]
static CORE0: [Row; CORE0_ROWS.len()] = CORE0_ROWS;
#[link_section = ".rodata.check"]
static CORE0_TEMPLATE: Scratch = TEMPLATE;
#[no_mangle]
#[link_section = ".rodata.check"]
static XM1_CHECK_PLAN_CORE0: Plan = Plan {
    rows: CORE0.as_ptr(),
    end: unsafe { CORE0.as_ptr().add(CORE0_ROWS.len()) },
    block: CHECK_BLOCKS[0],
    template: &CORE0_TEMPLATE,
    helpers: helpers(&CORE0_ROWS),
};

#[link_section = ".rodata.check_core1"]
static CORE1: [Row; CORE1_ROWS.len()] = CORE1_ROWS;
#[link_section = ".rodata.check_core1"]
static CORE1_TEMPLATE: Scratch = TEMPLATE;
#[no_mangle]
#[link_section = ".rodata.check_core1"]
static XM1_CHECK_PLAN_CORE1: Plan = Plan {
    rows: CORE1.as_ptr(),
    end: unsafe { CORE1.as_ptr().add(CORE1_ROWS.len()) },
    block: CHECK_BLOCKS[1],
    template: &CORE1_TEMPLATE,
    helpers: helpers(&CORE1_ROWS),
};

const _: () = assert!(SCRATCH_BYTES == 128 && core::mem::size_of::<Row>() == 48 && core::mem::size_of::<Plan>() == 24);
const _: () = assert!(JOURNAL == 0 && THUMB_RAN == STARTED << 2 && THUMB_PASSED == STARTED << 3 && DONE == STARTED << 1);
const _: () = assert!(check::HELPER_MASK == 0x3f);

// The frame: the scratch block, then the current row (128), the plan (132), the failed helpers (136, 140), the first
// failure as `check::STATE` holds it (144), the failure count (148), the entry (152), the CPSR after the call (156), and
// r0 to r10 and r12 after it (160). `cmn r11, #1` clears NZCV for the call, a stack address being below 0x7fffffff.
global_asm!(
    r#"
    .macro check_runner name
    .p2align 2
9:  .word {pattern} + 4, {pattern} + 5, {pattern} + 6, {pattern} + 7, {pattern} + 8, {pattern} + 9, {pattern} + 12
    .type \name, %function
\name:
    push {{r4, lr}}
    sub sp, sp, #208
    ldr r5, [r4]
    str r5, [sp, #128]
    str r4, [sp, #132]
    mov r0, #0
    str r0, [sp, #136]
    str r0, [sp, #140]
    str r0, [sp, #144]
    str r0, [sp, #148]
    ldr r3, [r4, #8]
    movw r0, #:lower16:{tick}
    movt r0, #:upper16:{tick}
    ldr r0, [r0]
    str r0, [r3, #{start}]
1:  ldr r4, [sp, #132]
    ldr r5, [sp, #128]
    ldr r0, [r4, #4]
    cmp r5, r0
    beq 8f
    ldr r6, [r5, #44]
    ldr r3, [r4, #8]
    and r7, r6, #0x3f
    orr r0, r7, #0x40000000
    str r0, [r3, #{state}]
    orr r0, r7, #{started}
    strh r0, [r3]
    ldr r8, [r4, #12]
    mov r9, sp
    mov r10, #4
2:  ldm r8!, {{r0, r1, r2, r3, r7, r11, r12, lr}}
    stm r9!, {{r0, r1, r2, r3, r7, r11, r12, lr}}
    subs r10, r10, #1
    bne 2b
    ldr r0, [r5]
    str r0, [sp, #152]
    ldmib r5, {{r0, r1, r2, r3}}
    tst r6, #0x40
    addne r0, r0, sp
    tst r6, #0x80
    addne r1, r1, sp
    tst r6, #0x100
    addne r2, r2, sp
    tst r6, #0x200
    addne r3, r3, sp
    adr r12, 9b
    ldm r12, {{r4, r5, r6, r7, r8, r9, r12}}
    mov r11, sp
    mvn r10, r11
    ldr lr, [sp, #152]
    cmn r11, #1
    blx lr
    mrs lr, cpsr
    cmp r11, sp
    mvnne r11, r10
    movne sp, r11
    orrne lr, lr, #0x100000
    str lr, [sp, #156]
    add lr, sp, #160
    stm lr, {{r0, r1, r2, r3, r4, r5, r6, r7, r8, r9, r10, r12}}
    ldr r5, [sp, #128]
    ldr r6, [r5, #44]
    mov r7, #0
    add r8, r5, #20
    add r9, sp, #160
    mov r10, #0
4:  ldr r0, [r8], #4
    ldr r1, [r9], #4
    lsr r2, r6, r10
    tst r2, #0x400
    addne r0, r0, sp
    tst r2, #0x8000
    bne 5f
    cmp r0, r1
    beq 5f
    cmp r10, #0
    orreq r7, r7, #1
    orrne r7, r7, #2
5:  add r10, r10, #1
    cmp r10, #4
    addeq r9, r9, #28
    cmp r10, #5
    bne 4b
    ldr r0, [sp, #156]
    tst r0, #0x100000
    orrne r7, r7, #8
    tst r6, #0x100000
    bne 5f
    eor r1, r0, r6
    lsrs r1, r1, #28
    orrne r7, r7, #4
5:  add r8, sp, #176
    adr r9, 9b
    mov r10, #6
6:  ldr r0, [r8], #4
    ldr r1, [r9], #4
    cmp r0, r1
    orrne r7, r7, #8
    subs r10, r10, #1
    bne 6b
    ldr r0, [sp, #200]
    mvn r1, r11
    cmp r0, r1
    orrne r7, r7, #8
    mov r0, #0
    mov r8, sp
    add r9, sp, #128
7:  ldr r1, [r8], #4
    eor r0, r1, r0, ror #27
    cmp r8, r9
    bne 7b
    ldr r1, [r5, #40]
    cmp r0, r1
    orrne r7, r7, #16
    cmp r7, #0
    beq 7f
    and r8, r6, #0x3f
    add r9, sp, #136
    tst r8, #0x20
    addne r9, r9, #4
    and r10, r8, #0x1f
    mov r0, #1
    lsl r0, r0, r10
    ldr r1, [r9]
    tst r1, r0
    orr r1, r1, r0
    str r1, [r9]
    ldreq r2, [sp, #148]
    addeq r2, r2, #1
    streq r2, [sp, #148]
    ldr r2, [sp, #144]
    cmp r2, #0
    bne 7f
    orr r2, r8, r7, lsl #8
    str r2, [sp, #144]
    ldr r4, [sp, #132]
    ldr r3, [r4, #8]
    ldr r0, [sp, #160]
    str r0, [r3, #{observed}]
7:  add r5, r5, #48
    str r5, [sp, #128]
    b 1b
8:  ldr r3, [r4, #8]
    ldr r0, [r4, #16]
    ldr r1, [sp, #136]
    bic r0, r0, r1
    str r0, [r3, #{pass}]
    ldr r0, [r4, #20]
    ldr r1, [sp, #140]
    bic r0, r0, r1
    str r0, [r3, #{pass} + 4]
    ldr r0, [sp, #144]
    ldr r1, [sp, #148]
    orr r2, r0, r1, lsl #16
    orr r2, r2, #0xc0000000
    str r2, [r3, #{state}]
    and r0, r0, #0x3f
    orr r0, r0, r1, lsl #{count_shift}
    orr r0, r0, #({started} | {done})
    strh r0, [r3]
    add sp, sp, #208
    pop {{r4, pc}}
    .size \name, . - \name
    .endm

    .pushsection .text.check_entry, "ax", %progbits
    .arm
    .global xm1_check_media
    .type xm1_check_media, %function
xm1_check_media:
    push {{r0, r1, r2, r3, r4, r5, r6, r7, r8, r9, r10, r11, r12, lr}}
    movw r4, #:lower16:XM1_CHECK_PLAN_CORE0
    movt r4, #:upper16:XM1_CHECK_PLAN_CORE0
    bl xm1_check_run_core0
    ldr r4, [r4, #8]
    ldrh r5, [r4]
    orr r5, r5, #{thumb_ran}
    strh r5, [r4]
    add r0, r4, #{thumb}
    mov r1, #0
    str r1, [r0]
    str r1, [r0, #4]
    str r1, [r0, #8]
    bl xm1_thumb_probe
    ldr r0, [r4, #{thumb}]
    cmp r0, #2
    ldreq r0, [r4, #{thumb} + 4]
    movweq r1, #0x0110
    movteq r1, #0x008e
    cmpeq r0, r1
    ldreq r0, [r4, #{thumb} + 8]
    addeq r1, r1, #0x110
    cmpeq r0, r1
    orreq r5, r5, #{thumb_passed}
    strheq r5, [r4]
    pop {{r0, r1, r2, r3, r4, r5, r6, r7, r8, r9, r10, r11, r12, lr}}
    b xm1_media_task
    .size xm1_check_media, . - xm1_check_media
    check_runner xm1_check_run_core0
    .popsection

    .pushsection .text.check_core1, "ax", %progbits
    .arm
    .global xm1_check_idle
    .type xm1_check_idle, %function
xm1_check_idle:
    str r11, [sp, #-4]!
    mrc p14, 0, r12, c2, c0, 0
    sub r12, r12, #0x4000
    cmp r12, #3
    beq xm1_idle_resume
    push {{r0, r1, r2, r3, r4, r5, r6, r7, r8, r9, r10, r12, lr}}
    movw r4, #:lower16:XM1_CHECK_PLAN_CORE1
    movt r4, #:upper16:XM1_CHECK_PLAN_CORE1
    bl xm1_check_run_core1
    pop {{r0, r1, r2, r3, r4, r5, r6, r7, r8, r9, r10, r12, lr}}
    b xm1_idle_resume
    .size xm1_check_idle, . - xm1_check_idle
    check_runner xm1_check_run_core1
    .popsection

    .pushsection .text.check_media_hook, "ax", %progbits
    .arm
    b xm1_check_media
    .popsection
    .pushsection .text.check_idle_hook, "ax", %progbits
    .arm
    b xm1_check_idle
    .popsection
"#,
    pattern = const PATTERN,
    tick = const TICK_CELL,
    start = const START,
    state = const STATE,
    observed = const OBSERVED,
    pass = const PASS,
    thumb = const THUMB,
    started = const STARTED,
    done = const DONE,
    count_shift = const COUNT_SHIFT,
    thumb_ran = const THUMB_RAN,
    thumb_passed = const THUMB_PASSED,
);
