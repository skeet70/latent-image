@ The copies and clears the compiler calls. Its own library moves a word at a time and is weak, so the link takes these.
    .syntax unified
    .thumb

    .macro thumb_function name
    .global \name
    .type \name,%function
    .thumb_func
\name:
    .endm

    .section .text.xm1_root_copy,"ax",%progbits
    .p2align 2
@ (to, from, bytes). Not both on a word: the library's `memcpy`.
    thumb_function __aeabi_memcpy
    orr r3, r0, r1
    lsls r3, r3, #30
    bne.w memcpy
    thumb_function __aeabi_memcpy4
    thumb_function __aeabi_memcpy8
    push {r4-r9, lr}
    subs r2, r2, #32
    blo 2f
1:  ldmia r1!, {r3-r9, r12}
    stmia r0!, {r3-r9, r12}
    subs r2, r2, #32
    bhs 1b
2:  adds r2, r2, #28
    bmi 4f
3:  ldr r3, [r1], #4
    str r3, [r0], #4
    subs r2, r2, #4
    bpl 3b
4:  adds r2, r2, #4
    beq 6f
5:  ldrb r3, [r1], #1
    strb r3, [r0], #1
    subs r2, r2, #1
    bne 5b
6:  pop {r4-r9, pc}
    .size __aeabi_memcpy4, . - __aeabi_memcpy4

    .section .text.xm1_root_clear,"ax",%progbits
    .p2align 2
@ (at, bytes)
    thumb_function __aeabi_memclr4
    thumb_function __aeabi_memclr8
    push {r4, lr}
    movs r2, #0
    movs r3, #0
    movs r4, #0
    mov r12, r2
    subs r1, r1, #16
    blo 2f
1:  stmia r0!, {r2-r4, r12}
    subs r1, r1, #16
    bhs 1b
2:  adds r1, r1, #12
    bmi 4f
3:  str r2, [r0], #4
    subs r1, r1, #4
    bpl 3b
4:  adds r1, r1, #4
    beq 6f
5:  strb r2, [r0], #1
    subs r1, r1, #1
    bne 5b
6:  pop {r4, pc}
    .size __aeabi_memclr4, . - __aeabi_memclr4
