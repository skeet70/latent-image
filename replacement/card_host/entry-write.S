.syntax unified
.arm
.section .text.card_entry_write,"ax",%progbits
.global card_entry_write
.type card_entry_write,%function
card_entry_write:
    b xm1_card_write
.size card_entry_write, .-card_entry_write
