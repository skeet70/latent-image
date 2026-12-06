@ Fixed A32 bodies timed by lib.rs, each `void body(u32 count, const u32 *buffer)`.
@ Instruction counts per call are `record::body_instructions`.
    .syntax unified
    .arm
    .text

@ count iterations of SUBS and BNE.
    .global timer_sampler_tight
    .type timer_sampler_tight, %function
    .balign 4
timer_sampler_tight:
1:  subs r0, r0, #1
    bne 1b
    bx lr
    .size timer_sampler_tight, .-timer_sampler_tight

@ count blocks of 64 ADDs, each reading the previous one's result.
    .global timer_sampler_dependent_add
    .type timer_sampler_dependent_add, %function
    .balign 4
timer_sampler_dependent_add:
    mov r2, #0
1:
    .rept 64
    add r2, r2, #1
    .endr
    subs r0, r0, #1
    bne 1b
    bx lr
    .size timer_sampler_dependent_add, .-timer_sampler_dependent_add

@ count blocks of 32 independent MOV-immediate, ADD pairs: dual-issue case C (DDI 0363E 14.23).
    .global timer_sampler_independent_mix
    .type timer_sampler_independent_mix, %function
    .balign 4
timer_sampler_independent_mix:
    mov r12, #0
1:
    .rept 32
    mov r2, #1
    add r3, r12, #1
    .endr
    subs r0, r0, #1
    bne 1b
    bx lr
    .size timer_sampler_independent_mix, .-timer_sampler_independent_mix

@ count blocks of 64 LDRs over buffer[0..64], results unused.
    .global timer_sampler_warm_loads
    .type timer_sampler_warm_loads, %function
    .balign 4
timer_sampler_warm_loads:
1:
    .set offset, 0
    .rept 32
    ldr r2, [r1, #offset]
    ldr r3, [r1, #offset + 4]
    .set offset, offset + 8
    .endr
    subs r0, r0, #1
    bne 1b
    bx lr
    .size timer_sampler_warm_loads, .-timer_sampler_warm_loads
