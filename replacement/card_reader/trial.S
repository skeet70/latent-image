.syntax unified
.arm
.section .text.card_reader_open_branch,"ax",%progbits
    b xm1_card_reader_open

@ The instruction the branch at 0x701634 replaces, then stock's open.
.section .text.card_reader_stock_open,"ax",%progbits
.global card_reader_stock_open
.type card_reader_stock_open,%function
card_reader_stock_open:
    push {r4, r5, r6, r7, r8, r9, r10, r11, lr}
    b card_reader_stock_open_rest
.size card_reader_stock_open, .-card_reader_stock_open
