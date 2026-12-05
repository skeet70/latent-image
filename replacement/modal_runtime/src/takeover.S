.syntax unified
.arm
@ The published branch at 0x00bfb028 lands here for every machine id.
.section .text.rb_modal_entry,"ax",%progbits
.balign 4
.global rb_modal_entry
.type rb_modal_entry,%function
rb_modal_entry:
    b rb_modal_dispatch
.size rb_modal_entry, .-rb_modal_entry
