.syntax unified
.arm

@ The case image's copies of the bank trampolines present.rs calls (menu/recipe_bank_arm.S), and a halt that spins.
.macro RB_CASE_TRAMPOLINE name, addr
.section .text.\name,"ax",%progbits
.balign 4
.global \name
.type \name,%function
\name:
    movw r12, #(\addr & 0xffff)
    movt r12, #((\addr >> 16) & 0xffff)
    bx      r12
.size \name, .-\name
.endm

RB_CASE_TRAMPOLINE rb_call_redraw, 0x00d38d98
RB_CASE_TRAMPOLINE rb_lifecycle_class, 0x0061d1f4
RB_CASE_TRAMPOLINE rb_lifecycle_token, 0x0061d244
RB_CASE_TRAMPOLINE rb_lifecycle_node, 0x0061d154
RB_CASE_TRAMPOLINE rb_lifecycle_mode_d0, 0x006394d0
RB_CASE_TRAMPOLINE rb_lifecycle_current, 0x0061c93c

.section .text.rb_call_preview_clear,"ax",%progbits
.balign 4
.global rb_call_preview_clear
.type rb_call_preview_clear,%function
rb_call_preview_clear:
    mov     r0, #0
    movw    r12, #0x5944
    movt    r12, #0x0063
    bx      r12
.size rb_call_preview_clear, .-rb_call_preview_clear

.section .text.rb_unit_halt,"ax",%progbits
.balign 4
.global rb_unit_halt
.type rb_unit_halt,%function
rb_unit_halt:
    b       rb_unit_halt
.size rb_unit_halt, .-rb_unit_halt
