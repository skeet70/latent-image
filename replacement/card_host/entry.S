.syntax unified
.arm
.section .text.card_entry_read,"ax",%progbits
.global card_entry_read
.type card_entry_read,%function
card_entry_read:
    b xm1_card_read
.size card_entry_read, .-card_entry_read
