@ The shutter's motors and the other known outputs to their idle level before core 0 parks or waits on. A link of its own, so
@ that one stage can put it in any image with the witness; the stage writes the branch at `xm1_idle_fault_tail`.
    .syntax unified
    .section .text.idle_park, "ax", %progbits
    .arm
    .p2align 2

@ Reached by the `bl` to W2 at 0xb25028, with r0, r1 and lr W2's. The marker at 0x40b287fc is set before the first store, so
@ an entry after a fault in a store or in W2 leaves the pads alone. W2 counts its own entries only after this code.
    .global xm1_idle_fault
    .type xm1_idle_fault, %function
xm1_idle_fault:
    movw r2, #0x87fc
    movt r2, #0x40b2
    ldr r3, [r2]
    cmp r3, #0
    bne xm1_idle_fault_tail
    mov r3, #1
    str r3, [r2]
    dsb
    adr r12, outputs
1:  ldr r2, [r12], #4
    cmp r2, #0
    beq 2f
    ldr r3, [r12], #4
    str r3, [r2]
    b 1b
2:  dsb
    .global xm1_idle_fault_tail
xm1_idle_fault_tail:
    udf #0

@ Levels before functions: a level register can hold 1 behind the hardware function.
outputs:
    .word 0xfff89040, 0x00070000    @ motor A, 1.1 and 1.2; 1.0, which stock hands to the image unit in turn with 7.3
    .word 0xfff890c0, 0x00b00000    @ drive B, 3.4 and 3.5; position sensors, 3.7
    .word 0xfff891c0, 0x003b0000    @ curtain outputs 7.0 and 7.1, 7.3, charger 7.4, flash trigger 7.5
    .word 0xfff89080, 0x80000000    @ lens supply 2.15, then 2.14
    .word 0xfff89080, 0x40000000
    .word 0xfff89080, 0x08000000    @ gate of the cleaning drive, 2.11
    .word 0xfff8904c, 0x003f0000    @ the pins of ports 1, 3 and 7 to GPIO
    .word 0xfff890cc, 0xcf000000
    .word 0xfff891cc, 0x0fcf0000
    .word 0
    .size xm1_idle_fault, . - xm1_idle_fault

@ In a bounded wait's loop in place of `cmp r12, #199` at 0xb2806c: r12 the wraps so far, r2 the last timer count, r0, r1,
@ r3, lr and sp the wait's. After 20 wraps (200 ms) core 0 stops both motors by their levels alone and the loop reads the
@ timer again.
    .global xm1_idle_wait
    .type xm1_idle_wait, %function
xm1_idle_wait:
    cmp r12, #20
    bne 1f
    mrc p14, 0, r12, c2, c0, 0
    eor r12, r12, #0x4000
    cmp r12, #3
    bne 2f
    movw r12, #0x9000
    movt r12, #0xfff8
    mov r2, #0x00060000
    str r2, [r12, #0x40]
    mov r2, #0x00300000
    str r2, [r12, #0xc0]
    dsb
2:  b xm1_spin_read_timer
1:  cmp r12, #199
    b xm1_spin_after_count
    .size xm1_idle_wait, . - xm1_idle_wait
