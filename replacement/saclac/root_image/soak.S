@ Step 1's Thumb soak: a task of its own runs IT blocks with interrupts on while stock runs Task 43, and the interrupt
@ exits count the returns into one.
@
@ XM1_ROOT_RECORD, at a fixed address (root-image.ld):
@   +0x00 messages Task 43 staged           +0x10 wrong soak results
@   +0x04 Task 43: 1 waiting, 2 running     +0x14 exits with IT set, to the task they interrupted
@   +0x08 ticks Task 43 waited              +0x18 exits with IT set, after a switch
@   +0x0c soak bursts of 2 * PAIRS results  +0x1c the last wrong result, or a refused start's status
@   +0x20 bytes of Task 43's stack used     +0x24 its base; both after each soak burst
@ The word before it, XM1_ROOT_IMAGE_CRC: CRC-32 of the image's code and constants in RAM, once before the first burst.
    .syntax unified

    .equ SOAK_TASK, 42              @ never created by stock; the class word 0x7cae40 puts it on core 0
    .equ SOAK_PRIORITY, 14          @ one above the idle tasks
    .equ SOAK_STACK_BYTES, 0x400
    .equ PAIRS, 21504               @ 2.9 ms: past a timer interrupt 2.8 ms after a tick
    .equ TICK_MS, 10
    .equ SLEEPS, 3                  @ the last of each three sleeps is a tick longer, so bursts meet every timer phase

    .macro arm_function name
    .section .text.\name,"ax",%progbits
    .arm
    .global \name
    .type \name,%function
    .p2align 2
\name:
    .endm

    .equ TASK43_CREATION, 0x4005c53c    @ its entry in the creation table 0x4005beac: stack bytes +0x10, base +0x14
    .equ TASK43_PAINT, 0x2b2b2b2b
    .equ SOAK_STACK_WORDS, 0x40a5b34c   @ 0x725dd8 takes a stack left here (0x725e0c), as for Task 43

@ Replaces the owned constructor's call of 0xfea408 at 0xef8d48, after Task 43's creation. 0xfea408 takes no argument.
    arm_function xm1_root_start_soak
    push {r4, lr}
    ldr r4, =SOAK_STACK_WORDS
    ldm r4, {r0, r1}
    orrs r0, r0, r1
    bne 1f
    ldr r0, =xm1_root_soak_stack
    mov r1, #SOAK_STACK_BYTES
    stm r4, {r0, r1}
    ldr r0, =xm1_root_soak_descriptor
    bl xm1_stock_create_task
    cmp r0, #0
1:  ldrne r4, =XM1_ROOT_RECORD
    strne r0, [r4, #0x1c]
    pop {r4, lr}
    b xm1_stock_after_task43
    .ltorg
    .size xm1_root_start_soak, . - xm1_root_start_soak

    arm_function xm1_root_soak
    ldr r0, =__root_start
    ldr r1, =__root_constants_end
    ldr r3, =0xedb88320
    mvn r2, #0
1:  ldr r12, [r0], #4
    eor r2, r2, r12
    mov r12, #32
2:  lsrs r2, r2, #1
    eorcs r2, r2, r3
    subs r12, r12, #1
    bne 2b
    cmp r0, r1
    blo 1b
    mvn r2, r2
    ldr r4, =XM1_ROOT_RECORD
    str r2, [r4, #-4]
    mov r5, #SLEEPS
1:  mov r0, #PAIRS
    .global xm1_root_soak_call          @ the control images replace this call
xm1_root_soak_call:
    blx xm1_root_soak_burst
    cmp r0, #0
    ldrne r2, [r4, #0x10]
    addne r2, r2, r0
    strne r2, [r4, #0x10]
    strne r1, [r4, #0x1c]
    ldr r2, [r4, #0xc]
    add r2, r2, #1
    str r2, [r4, #0xc]
    ldr r1, =TASK43_CREATION
    ldr r0, [r1, #0x10]
    ldr r1, [r1, #0x14]
    cmp r1, #0
    beq 3f
    str r1, [r4, #0x24]
    add r0, r0, r1
    ldr r3, =TASK43_PAINT
2:  ldr r2, [r1], #4
    cmp r2, r3
    beq 2b
    sub r1, r1, #4
    sub r0, r0, r1
    str r0, [r4, #0x20]
3:  subs r5, r5, #1
    movne r0, #TICK_MS
    moveq r0, #(2 * TICK_MS)
    moveq r5, #SLEEPS
    bl xm1_stock_sleep
    b 1b
    .ltorg
    .size xm1_root_soak, . - xm1_root_soak

@ r0 pairs of probes, one with each outcome. Returns the count of wrong results and the last one.
    .section .text.xm1_root_soak_burst,"ax",%progbits
    .thumb
    .global xm1_root_soak_burst
    .type xm1_root_soak_burst,%function
    .p2align 2
xm1_root_soak_burst:
    push {r4, r5, r6, r7, lr}
    mov r4, r0
    movs r5, #0
    movs r6, #0
    movw r7, #0x0110
    movt r7, #0x008e
1:  movs r0, #1
    bl soak_probe
    cmp r0, r7
    beq 2f
    adds r5, #1
    mov r6, r0
2:  movs r0, #0
    bl soak_probe
    add r1, r7, #0x110
    cmp r0, r1
    beq 3f
    adds r5, #1
    mov r6, r0
3:  subs r4, #1
    bne 1b
    mov r0, r5
    mov r1, r6
    pop {r4, r5, r6, r7, pc}
    .size xm1_root_soak_burst, . - xm1_root_soak_burst

@ `replacement/witness/thumb-probe.S`'s body: 0x008e0110 for r0 = 1, 0x008e0220 for 0.
    .type soak_probe,%function
    .p2align 2
soak_probe:
    movs r1, #0
    movs r2, #0
    movw r3, #1000
    mov.w r12, #7
    udiv r3, r3, r12
    cmp r0, #1
    ittee eq
    addeq r1, #0x10
    addeq.w r2, r2, #0x100
    addne r1, #0x20
    addne.w r2, r2, #0x200
    orr.w r0, r1, r2
    orr.w r0, r0, r3, lsl #16
    bx lr
    .size soak_probe, . - soak_probe

@ The interrupt exits. IT[7:2] is SPSR[15:10] and IT[1:0] is SPSR[26:25]; inside an IT block one of them is not 0.
@ Both run with IRQ masked. A return K10 makes to the interrupted task after a reschedule passes neither.

@ From the stub at 0x40360 when the status it wrote has IT set; 0x40364 restores r0-r3.
    arm_function xm1_root_count_return
    ldr r2, =XM1_ROOT_RECORD
    ldr r3, [r2, #0x14]
    add r3, r3, #1
    str r3, [r2, #0x14]
    b xm1_stock_exit_return
    .ltorg
    .size xm1_root_count_return, . - xm1_root_count_return

@ Replaces `pop {r4-r11}` at 0x437a4, where a task an interrupt switched out resumes. The status word is next on its
@ stack; the exit restores r0-r3 and reads r1 before that.
    arm_function xm1_root_count_resume
    pop {r4-r11}
    ldr r0, [sp]
    tst r0, #0xfc00
    tsteq r0, #0x6000000
    ldrne r2, =XM1_ROOT_RECORD
    ldrne r3, [r2, #0x18]
    addne r3, r3, #1
    strne r3, [r2, #0x18]
    b xm1_stock_resume_return
    .ltorg
    .size xm1_root_count_resume, . - xm1_root_count_resume

    .section .rodata.xm1_root_soak_descriptor,"a",%progbits
    .global xm1_root_soak_descriptor
    .type xm1_root_soak_descriptor,%object
    .p2align 2
xm1_root_soak_descriptor:
    .word SOAK_TASK, soak_name, SOAK_PRIORITY, SOAK_STACK_BYTES, xm1_root_soak, 0, 0
    .size xm1_root_soak_descriptor, . - xm1_root_soak_descriptor
soak_name:
    .asciz "SOAK"
    .p2align 2

    .section .bss.xm1_root_soak_stack,"aw",%nobits
    .global xm1_root_soak_stack
    .type xm1_root_soak_stack,%object
    .p2align 3
xm1_root_soak_stack:
    .space SOAK_STACK_BYTES
    .size xm1_root_soak_stack, . - xm1_root_soak_stack
