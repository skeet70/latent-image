@ KD4c: the owned vector entries, in retired fill. The frames are stock's (+0x100..+0x368), which the fault dispatcher,
@ the witness and the scheduler's interrupt return read.
    .syntax unified
    .arm

#ifdef DOMAIN_A
    .equ NESTING, 0x400545a4
    .equ IT_RETURNS, 0x40b206e0     @ vector_progress::IT_RETURNS, uncached
    .equ LAMP_STACK, 0xb29e00       @ witness-core1.ld's __spin_core0_stack_top
#else
    .equ LAMP_STACK, 0xb2a000       @ witness-core1.ld's __core1_stack_top
    .equ NESTING, 0x400e4564
#endif
    .equ IRQ_STACK, 0x70002000

    .macro entry name
    .section .text.vector_\name, "ax", %progbits
    .global xm1_vector_\name
    .type xm1_vector_\name, %function
xm1_vector_\name:
    .endm

    .macro fault_frame
    push {r12, lr}
    mrs lr, spsr
    push {r0-r11, r12, lr}
    .endm

    entry undefined
    push {r12, lr}
    mrs lr, spsr
    @ The link is the instruction's address plus 2 from Thumb and plus 4 from ARM.
    tst lr, #0x20
    ldr r12, [sp, #4]
    subne r12, r12, #2
    subeq r12, r12, #4
    str r12, [sp, #4]
    ldr r12, [sp]
    push {r0-r11, r12, lr}
    mov r0, #1
    mov r1, sp
    bl xm1_vector_vfp_owner
    pop {r0-r11, r12, lr}
    pop {r12, lr}
    movs pc, lr
    .size xm1_vector_undefined, . - xm1_vector_undefined

    entry reserved
    fault_frame
    mov r0, #5
    mov r1, sp
    b xm1_vector_dispatcher
    .size xm1_vector_reserved, . - xm1_vector_reserved

    @ FIQ mode's own stack pointer points into the interrupt stack.
    entry fiq
    movw sp, #:lower16:LAMP_STACK
    movt sp, #:upper16:LAMP_STACK
    sub lr, lr, #4
    fault_frame
    mov r0, #7
    mov r1, sp
    bl xm1_vector_fiq_hook
    pop {r0-r11}
    pop {r12, lr}
    msr SPSR_fsxc, lr
    ldm sp!, {r12, pc}^
    .size xm1_vector_fiq, . - xm1_vector_fiq

    entry svc
    push {r12, lr}
    mrs lr, spsr
    push {r12, lr}
    tst lr, #0x20
    ldr lr, [sp, #0xc]
    ldrhne lr, [lr, #-2]
    bicne lr, lr, #0xff00
    ldreq lr, [lr, #-4]
    biceq lr, lr, #0xff000000
    teq lr, #0
    bxeq r0
    push {r0-r11}
    mov r0, #2
    mov r1, sp
    b xm1_vector_dispatcher
    .size xm1_vector_svc, . - xm1_vector_svc

    entry irq
    mov sp, #0xd3
    msr CPSR_fc, sp
    push {r0, r1, r2, r3, r12, lr, pc}
    mov r0, #0xd2
    msr CPSR_fc, r0
    sub r0, lr, #4
    mrs r1, spsr
    and r2, r1, #0x40
    orr r2, r2, #0x93
    msr CPSR_fc, r2
    str r0, [sp, #0x18]
    push {r1}
    movw r2, #:lower16:NESTING
    movt r2, #:upper16:NESTING
    ldr r3, [r2]
    add r0, r3, #1
    str r0, [r2]
    cmp r3, #0
    bne 1f
    mov r2, sp
    movw sp, #:lower16:IRQ_STACK
    movt sp, #:upper16:IRQ_STACK
    push {r2}
1:
    bl xm1_vector_open
    mrs r2, cpsr
    bic r2, r2, #0x80
    msr CPSR_fc, r2
    cmp r0, #0
    blxne r0
    mrs r2, cpsr
    and r2, r2, #0x40
    orr r2, r2, #0x93
    msr CPSR_fc, r2
    bl xm1_vector_close
    @ ExitClass: 0 nested, 1 dispatch, 2 outer return.
    cmp r0, #0
    beq 2f
    ldm sp!, {r1}
    mov sp, r1
    cmp r0, #1
    beq xm1_vector_dispatch
2:
    ldm sp!, {r1}
    mrs r2, cpsr
    and r2, r2, #0x40
    bic r1, r1, #0x140
    orr r1, r1, r2
    msr SPSR_fsxc, r1
#ifdef DOMAIN_A
    @ IT[7:2] is SPSR[15:10] and is never 0 inside an IT block.
    tst r1, #0xfc00
    movwne r2, #:lower16:IT_RETURNS
    movtne r2, #:upper16:IT_RETURNS
    ldrne r3, [r2]
    addne r3, r3, #1
    strne r3, [r2]
#endif
    ldm sp!, {r0, r1, r2, r3, r12, lr, pc}^
    .size xm1_vector_irq, . - xm1_vector_irq

    .section .note.GNU-stack, "", %progbits
