@ For an image whose core 1 has its own witness: the shutter's motors in that witness's wait loop, where core 0 waits for a
@ lock of domain B. A link of its own beside idle-park.S.
    .syntax unified
    .section .text.idle_park_core1, "ax", %progbits
    .arm
    .p2align 2

@ In place of `cmp r12, #200` at 0xb2a0e0: r12 the wraps since the loop's last frame, r2 the last timer count, r0, r1, r3, lr
@ and sp the wait's. At 20 wraps (200 ms) core 0 stops both motors by their levels alone, and the loop reads the timer again.
    .global xm1_idle_own_wait
    .type xm1_idle_own_wait, %function
xm1_idle_own_wait:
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
2:  b xm1_core1_read_timer
1:  cmp r12, #200
    b xm1_core1_after_count
    .size xm1_idle_own_wait, . - xm1_idle_own_wait
