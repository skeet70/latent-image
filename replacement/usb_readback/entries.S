@ The places in stock that USB1 changes, the copy loop, and the filter in front of the fault dispatcher.
.syntax unified
.arm

.equ STOCK_FAULT, 0x00040cac
.equ DATA_ABORT, 4
.equ FRAME_PC, 0x3c

@ Stock's reset of the controller.
.section .text.usb_reset,"ax",%progbits
    b xm1_usb_start

@ The cable bit for all of stock's USB code: none.
.section .text.usb_cable,"ax",%progbits
    mov r0, #0
    bx lr

@ Stock's look at the cable during the start: nothing found.
.section .text.usb_cable_at_start,"ax",%progbits
    mov r0, #0
    bx lr

@ The end of standby reads the cable's register into r3.
.section .text.usb_cable_after_standby,"ax",%progbits
    mov r3, #0

@ Image 4's prefetch and data entries jump through this word.
.section .data.usb_fault_word,"a",%progbits
    .word xm1_usb_fault_filter

@ u32 xm1_usb_copy(from, to, bytes)
.section .text.xm1_usb_copy,"ax",%progbits
.global xm1_usb_copy
.type xm1_usb_copy, %function
xm1_usb_copy:
    orr r12, r0, r1
    tst r12, #3
    bne 2f
1:  cmp r2, #4
    blo 2f
usb_load_word:
    ldr r12, [r0], #4
    str r12, [r1], #4
    sub r2, r2, #4
    b 1b
2:  cmp r2, #0
    beq 3f
usb_load_byte:
    ldrb r12, [r0], #1
    strb r12, [r1], #1
    sub r2, r2, #1
    b 2b
3:  mov r0, #0
    bx lr
usb_copy_aborted:
    mov r0, #1
    bx lr
.size xm1_usb_copy, . - xm1_usb_copy

@ r0 the kind, r1 the frame. An abort of one of the two loads ends the copy; all else is stock's.
.section .text.xm1_usb_fault_filter,"ax",%progbits
.global xm1_usb_fault_filter
.type xm1_usb_fault_filter, %function
xm1_usb_fault_filter:
    cmp r0, #DATA_ABORT
    bne 9f
    ldr r2, [r1, #FRAME_PC]
    ldr r3, =usb_load_word
    ldr r12, =usb_load_byte
    cmp r2, r3
    cmpne r2, r12
    bne 9f
    mrc p15, 0, r2, c5, c0, 0
    movw r3, #0x40f
    and r2, r2, r3
    @ No region, alignment, bus error, permission. 0x406 is the late error of an earlier write.
    cmp r2, #0x0
    cmpne r2, #0x1
    cmpne r2, #0x8
    cmpne r2, #0xd
    bne 9f
    ldr r2, =usb_copy_aborted
    str r2, [r1, #FRAME_PC]
    mov sp, r1
    pop {r0-r12, lr}
    pop {r12, lr}
    movs pc, lr
9:  ldr r2, =STOCK_FAULT
    bx r2
.ltorg
.size xm1_usb_fault_filter, . - xm1_usb_fault_filter
