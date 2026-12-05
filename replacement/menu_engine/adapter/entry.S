.syntax unified
.arm

@ The published branch at 0x00bf95c8 lands here with the stage event in r0-r3;
@ rb_menu_engine_apply returns FUN_00bf95c8's result.
.section .text.rb_menu_engine_entry,"ax",%progbits
.balign 4
.global rb_menu_engine_entry
.type rb_menu_engine_entry,%function
rb_menu_engine_entry:
    b       rb_menu_engine_apply
.size rb_menu_engine_entry, .-rb_menu_engine_entry

.macro RB_MENU_ENGINE_CALL name, addr
.section .text.\name,"ax",%progbits
.balign 4
.global \name
.type \name,%function
\name:
    push    {r4, lr}
    movw    r12, #:lower16:\addr
    movt    r12, #:upper16:\addr
    blx     r12
    pop     {r4, pc}
.size \name, .-\name
.endm

RB_MENU_ENGINE_CALL rb_menu_engine_call_availability, 0x00d52684
RB_MENU_ENGINE_CALL rb_menu_engine_call_initial_row, 0x00d588b8
RB_MENU_ENGINE_CALL rb_menu_engine_call_notify, 0x00d5b350

@ The AEABI copy and clear helpers the engine's struct moves call, kept in the
@ engine region so the link takes nothing from compiler_builtins.
.section .text.rb_menu_engine_mem,"ax",%progbits
.balign 4
.global __aeabi_memcpy
.global __aeabi_memcpy4
.global __aeabi_memcpy8
.type __aeabi_memcpy,%function
.type __aeabi_memcpy4,%function
.type __aeabi_memcpy8,%function
__aeabi_memcpy:
__aeabi_memcpy4:
__aeabi_memcpy8:
    cmp     r2, #0
    bxeq    lr
1:
    ldrb    r3, [r1], #1
    strb    r3, [r0], #1
    subs    r2, r2, #1
    bne     1b
    bx      lr
.size __aeabi_memcpy, .-__aeabi_memcpy

.global __aeabi_memclr4
.global __aeabi_memclr8
.type __aeabi_memclr4,%function
.type __aeabi_memclr8,%function
__aeabi_memclr4:
__aeabi_memclr8:
    cmp     r1, #0
    bxeq    lr
    mov     r2, #0
1:
    strb    r2, [r0], #1
    subs    r1, r1, #1
    bne     1b
    bx      lr
.size __aeabi_memclr4, .-__aeabi_memclr4

@ r0 = UnitEntry, r1 = HaltClass, r2 = argument (menu_engine::halt). Stores them and the caller's lr after the
@ magic `RBHL`, then stops at the traced rb_unit_halt_site.
.section .text.rb_menu_engine_unit_halt,"ax",%progbits
.balign 4
.global rb_unit_halt
.type rb_unit_halt,%function
rb_unit_halt:
    movw    r12, #:lower16:rb_unit_halt_record
    movt    r12, #:upper16:rb_unit_halt_record
    str     r0, [r12, #4]
    str     r1, [r12, #8]
    str     r2, [r12, #12]
    str     lr, [r12, #16]
.global rb_unit_halt_site
rb_unit_halt_site:
    nop
1:
    b       1b
.size rb_unit_halt, .-rb_unit_halt

.section .data.rb_menu_engine_unit_halt_record,"aw",%progbits
.balign 4
.global rb_unit_halt_record
.type rb_unit_halt_record,%object
rb_unit_halt_record:
    .word   0x4c484252
    .word   0, 0, 0, 0
.size rb_unit_halt_record, .-rb_unit_halt_record
