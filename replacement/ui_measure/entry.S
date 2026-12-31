    .syntax unified
    .arm

    .equ MEASURE_TASK, 84           @ free in kernel-numbers.tsv; the class word 0x7caee8 puts it on core 0
    .equ MEASURE_PRIORITY, 14       @ one above the idle tasks
    .equ MEASURE_STACK_BYTES, 0x400
    .equ STACK_WORDS, 0x40a5b49c    @ 0x725dd8 takes a stack left here (0x725e0c)

@ Replaces the task constructor's call of 0xf4c368 at 0xef8d4c, which takes no argument.
    .section .text.xm1_ui_measure_start,"ax",%progbits
    .balign 4
    .global xm1_ui_measure_start
    .type xm1_ui_measure_start,%function
xm1_ui_measure_start:
    push {r4, lr}
    ldr r2, =STACK_WORDS
    ldm r2, {r0, r1}
    orrs r0, r0, r1
    bne 1f
    ldr r0, =xm1_ui_measure_stack
    mov r1, #MEASURE_STACK_BYTES
    stm r2, {r0, r1}
    ldr r0, =descriptor
    bl xm1_stock_create_task
1:  pop {r4, lr}
    b xm1_stock_after_tasks
    .ltorg
    .size xm1_ui_measure_start, . - xm1_ui_measure_start

    .section .rodata.descriptor,"a",%progbits
    .balign 4
descriptor:
    .word MEASURE_TASK, name, MEASURE_PRIORITY, MEASURE_STACK_BYTES, xm1_ui_measure, 0, 0
name:
    .asciz "DRAW"

    .section .bss.xm1_ui_measure_stack,"aw",%nobits
    .balign 8
xm1_ui_measure_stack:
    .space MEASURE_STACK_BYTES
