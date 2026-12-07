.syntax unified
.arm

@ The published branch at 0x00bf95c8 lands here with the stage event in r0-r3;
@ rb_menu_engine_apply returns FUN_00bf95c8's result. The caller's lr stays on
@ the caller's stack while the engine runs on its own stack,
@ [__rb_menu_engine_stack_limit, __rb_menu_engine_stack_top), above the painted
@ guard band [__rb_menu_engine_stack_bottom, __rb_menu_engine_stack_limit)
@ (menu/recipe_bank_ram_engine.ld). The busy word is taken with ldrex/strex; an
@ entry while it is held halts with HaltClass::EngineBusy and the entering
@ call's return address. A band word other than RB_MENU_ENGINE_STACK_PAINT at
@ return halts with HaltClass::EngineStackGuard and that word's address. A frame
@ larger than the band can step over it, and the band is read only at return.
.equ RB_UNIT_MENU_DISPATCH, 2
.equ RB_HALT_ENGINE_BUSY, 8
.equ RB_HALT_ENGINE_STACK_GUARD, 9
@ The fill of .menu_engine_data in menu/recipe_bank_ram_engine.ld.
.equ RB_MENU_ENGINE_STACK_PAINT, 0xa5c3c3a5

.section .text.rb_menu_engine_entry,"ax",%progbits
.balign 4
.global rb_menu_engine_entry
.type rb_menu_engine_entry,%function
rb_menu_engine_entry:
    push    {lr}
    movw    r12, #:lower16:rb_menu_engine_stack_state
    movt    r12, #:upper16:rb_menu_engine_stack_state
1:
    ldrex   lr, [r12]
    cmp     lr, #0
    bne     .Lrb_menu_engine_busy
    strex   lr, r12, [r12]
    cmp     lr, #0
    bne     1b
    dmb
    str     sp, [r12, #4]
    movw    r12, #:lower16:__rb_menu_engine_stack_top
    movt    r12, #:upper16:__rb_menu_engine_stack_top
    mov     sp, r12
    bl      rb_menu_engine_apply
    movw    r1, #:lower16:__rb_menu_engine_stack_bottom
    movt    r1, #:upper16:__rb_menu_engine_stack_bottom
    movw    r2, #:lower16:__rb_menu_engine_stack_limit
    movt    r2, #:upper16:__rb_menu_engine_stack_limit
    movw    r3, #(RB_MENU_ENGINE_STACK_PAINT & 0xffff)
    movt    r3, #(RB_MENU_ENGINE_STACK_PAINT >> 16)
1:
    ldr     r12, [r1], #4
    cmp     r12, r3
    bne     .Lrb_menu_engine_guard
    cmp     r1, r2
    blo     1b
    movw    r12, #:lower16:rb_menu_engine_stack_state
    movt    r12, #:upper16:rb_menu_engine_stack_state
    ldr     sp, [r12, #4]
    mov     r1, #0
    dmb
    str     r1, [r12]
    pop     {pc}
.Lrb_menu_engine_busy:
    ldr     r2, [sp]
    mov     r1, #RB_HALT_ENGINE_BUSY
    mov     r0, #RB_UNIT_MENU_DISPATCH
    bl      rb_unit_halt
.Lrb_menu_engine_guard:
    sub     r2, r1, #4
    mov     r1, #RB_HALT_ENGINE_STACK_GUARD
    mov     r0, #RB_UNIT_MENU_DISPATCH
    bl      rb_unit_halt
.size rb_menu_engine_entry, .-rb_menu_engine_entry

@ The busy word (nonzero while held) and the caller's sp below its saved lr.
.section .data.rb_menu_engine_stack_state,"aw",%progbits
.balign 4
.global rb_menu_engine_stack_state
.type rb_menu_engine_stack_state,%object
rb_menu_engine_stack_state:
    .word   0, 0
.size rb_menu_engine_stack_state, .-rb_menu_engine_stack_state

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

@ r0 = UnitEntry, r1 = HaltClass, r2 = argument (menu_engine::halt). Masks IRQ and FIQ, stores them and the
@ caller's lr after the magic `RBHL`, then stops at the traced rb_unit_halt_site.
.section .text.rb_menu_engine_unit_halt,"ax",%progbits
.balign 4
.global rb_unit_halt
.type rb_unit_halt,%function
rb_unit_halt:
    cpsid   if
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
