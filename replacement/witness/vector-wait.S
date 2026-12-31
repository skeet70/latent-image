@ KD4c: the global lock's wait as the owned interrupt vectors call it, over the bounded waits' bank (spin_stubs.rs). It
@ enters their loop as the vector's site and returns once the word reads 0. Bit 30 of r3 marks it, so the loop takes the
@ site from bits 24..29. Core 1's vector calls the same over core 1's waits (core1_stubs.rs), whose limit and frame it keeps.

    .syntax unified
    .arm

    .section .text.vector_wait, "ax", %progbits
    .global xm1_spin_vector_wait
    .type xm1_spin_vector_wait, %function
xm1_spin_vector_wait:
    mov r3, #0x40000000
    b xm1_spin_global_loop
    .size xm1_spin_vector_wait, . - xm1_spin_vector_wait

@ r12 is r3's top byte; the other sites' heads are ruled out.
    .type xm1_spin_vector_return, %function
xm1_spin_vector_return:
    cmp r12, #0x40
    bxeq lr
    b xm1_spin_head_vector_claim
    .size xm1_spin_vector_return, . - xm1_spin_vector_return

@ In place of `orr r0, r7, #page::code::CORE1`: also core 1's last vector_progress stage and its nesting count, saturating
@ at 7, from page::code::STAGE_SHIFT. r3 is dead there.
    .type xm1_spin_frame_stage, %function
xm1_spin_frame_stage:
    movw r0, #0x06dc                @ vector_progress::STAGES[1], uncached
    movt r0, #0x40b2
    ldr r0, [r0]
    ubfx r3, r0, #4, #4
    usat r3, #3, r3
    and r0, r0, #7
    orr r0, r0, r3, lsl #3
    orr r0, r7, r0, lsl #26
    orr r0, r0, #0x1000
    b xm1_spin_after_frame_word
    .size xm1_spin_frame_stage, . - xm1_spin_frame_stage

    .section .text.vector_wait_frame, "ax", %progbits
    b xm1_spin_frame_stage

    .section .text.vector_wait_blink_site, "ax", %progbits
    ubfx r3, r3, #24, #6

    .section .text.vector_wait_row_site, "ax", %progbits
    ubfx r2, r3, #24, #6

    .section .text.vector_wait_last_head, "ax", %progbits
    b xm1_spin_vector_return

    .section .text.vector_wait_core1, "ax", %progbits
    .global xm1_core1_vector_wait
    .type xm1_core1_vector_wait, %function
xm1_core1_vector_wait:
    mov r3, #0x40000000
    b xm1_core1_global_loop
    .size xm1_core1_vector_wait, . - xm1_core1_vector_wait

    .type xm1_core1_vector_return, %function
xm1_core1_vector_return:
    cmp r12, #0x40
    bxeq lr
    b xm1_core1_head_vector_claim
    .size xm1_core1_vector_return, . - xm1_core1_vector_return

    .section .text.vector_wait_core1_row_site, "ax", %progbits
    ubfx r2, r3, #24, #6

    .section .text.vector_wait_core1_last_head, "ax", %progbits
    b xm1_core1_vector_return

@ In xm1_core1_expired: 0 is the vector's site.
    .section .text.vector_wait_core1_frame_site, "ax", %progbits
    ands r1, r3, #0x3f000000
