@ The Thumb probe of the runtime-helper check: with interrupts masked, a Thumb-2 body with a divide and one IT block runs
@ once with each outcome. r0 names three words: the state (1 entered, 2 returned), then the results 0x008e0110 and
@ 0x008e0220. A link of its own, because the float census reads A32 only and refuses an ELF that holds Thumb code.
    .syntax unified
    .section .text.thumb_probe, "ax", %progbits
    .arm
    .global xm1_thumb_probe
    .type xm1_thumb_probe, %function
    .p2align 2
xm1_thumb_probe:
    push {r4, r5, r6, lr}
    mrs r5, cpsr
    cpsid i
    mov r4, r0
    mov r6, #1
    str r6, [r4]
    mov r0, #1
    blx thumb_body
    str r0, [r4, #4]
    mov r0, #0
    blx thumb_body
    str r0, [r4, #8]
    mov r6, #2
    str r6, [r4]
    msr cpsr_c, r5
    pop {r4, r5, r6, pc}
    .size xm1_thumb_probe, . - xm1_thumb_probe

    .thumb
    .type thumb_body, %function
    .p2align 2
thumb_body:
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
    .size thumb_body, . - thumb_body
