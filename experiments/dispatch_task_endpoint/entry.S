.syntax unified
.arm
.section .text.dispatch_task_endpoint_observe,"ax",%progbits
.align 2
.global dispatch_task_endpoint_observe
.type dispatch_task_endpoint_observe,%function
dispatch_task_endpoint_observe:
    ldr r1, [r0, #52]
    ldr r2, =0x00bfbd10
    cmp r1, r2
    bne .Lreturn
    ldr r1, [r0]
    cmp r1, #0
    bne .Lreturn
    add r1, r0, #56
    ldr r2, =0x00a4cdb8
    cmp r1, r2
    bne .Lreturn
    mrs r1, cpsr
    ldr r2, =0x010002ff
    and r1, r1, r2
    cmp r1, #0x53
    bne .Lreturn
    mrc p14, 0, r1, c2, c0, 0
    ldr r2, =0x00004003
    cmp r1, r2
    bne .Lreturn
    ldr r1, =0x400545a4
    ldr r1, [r1]
    cmp r1, #0
    bne .Lreturn
    ldr r1, =DTA2_CLAIM
    orr r1, r1, #0x40000000
    ldrex r2, [r1]
    cmp r2, #0
    bne .Lclaimed
    mov r2, #1
    strex r3, r2, [r1]
    cmp r3, #0
    bne .Lreturn
    dmb ish
    b dispatch_task_endpoint_observe_claimed
.Lclaimed:
    clrex
.Lreturn:
    bx lr
.size dispatch_task_endpoint_observe, .-dispatch_task_endpoint_observe
