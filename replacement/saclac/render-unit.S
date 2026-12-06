.syntax unified
.arm

@ FUN_00635944(0), the render unit's preview clear (rb_call_preview_clear of menu/recipe_bank_arm.S).
.section .text.rb_call_preview_clear,"ax",%progbits
.balign 4
.global rb_call_preview_clear
.type rb_call_preview_clear,%function
rb_call_preview_clear:
    mov     r0, #0
    b       xm1_stock_635944
.size rb_call_preview_clear, .-rb_call_preview_clear
