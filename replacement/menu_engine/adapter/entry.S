.syntax unified
.arm

@ The published branch at 0x00bf95c8 lands here with the stage event in r0-r3;
@ rb_menu_engine_apply returns FUN_00bf95c8's result. The engine runs on its
@ own stack, [__rb_menu_engine_stack_limit, __rb_menu_engine_stack_top), above
@ the painted guard band [__rb_menu_engine_stack_bottom,
@ __rb_menu_engine_stack_limit) (menu/recipe_bank_ram_engine.ld). An entry
@ while the stack is in use halts with HaltClass::EngineBusy and the entering
@ call's return address; a band word other than RB_MENU_ENGINE_STACK_PAINT at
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
    movw    r12, #:lower16:rb_menu_engine_stack_state
    movt    r12, #:upper16:rb_menu_engine_stack_state
    str     lr, [r12, #8]
    ldr     lr, [r12]
    cmp     lr, #0
    bne     .Lrb_menu_engine_busy
    mov     lr, #1
    str     lr, [r12]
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
    ldr     lr, [r12, #8]
    mov     r1, #0
    str     r1, [r12]
    bx      lr
.Lrb_menu_engine_busy:
    ldr     r2, [r12, #8]
    mov     r1, #RB_HALT_ENGINE_BUSY
    mov     r0, #RB_UNIT_MENU_DISPATCH
    bl      rb_unit_halt
.Lrb_menu_engine_guard:
    sub     r2, r1, #4
    mov     r1, #RB_HALT_ENGINE_STACK_GUARD
    mov     r0, #RB_UNIT_MENU_DISPATCH
    bl      rb_unit_halt
.size rb_menu_engine_entry, .-rb_menu_engine_entry

@ Busy word, the caller's sp and the caller's lr.
.section .data.rb_menu_engine_stack_state,"aw",%progbits
.balign 4
.global rb_menu_engine_stack_state
.type rb_menu_engine_stack_state,%object
rb_menu_engine_stack_state:
    .word   0, 0, 0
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

@ The terminal entry, shared: rb_unit_panic_enter (kind 1, r12 = 1) and rb_unit_halt (kind 0, r12 = 0) run it from
@ .Lrb_unit_terminal. Its first instructions mask IRQ and FIQ, so a handler's terminal path (a panic or halt in an
@ interrupt handler, entered with I clear) cannot be nested upon from here to its masked spin. The entry state is
@ restored at once only where rb_unit_park may park (HaltingCpu::may_park: SVC with I clear, sp outside the IRQ
@ ATCM [0x70000000, 0x70002000]), so a task's terminal path runs and parks as before; every other state stays masked
@ and rb_unit_park, seeing I set, spins. With r4 and r5 saved it sets this core's byte of rb_unit_terminal (core 0
@ runs loader A, core 1 loader B, told apart by the debug identity 0x4003 that rtos_own_first's
@ DebugIdentity::PRIMARY names), then compares this core's rb_unit_terminal_mark with the running task (the kernel's
@ running word, A 0x40054760 / B 0x400e4720). The mark is the running task's record with bit 0 = the kind of its
@ first entry. The same task back in the terminal path (from a record, a panic in the park's kernel calls, the sleep
@ included) goes to .Lrb_unit_reentered with r5 = that kind; without a running task (word 0) nothing is taken as a
@ re-entry. Otherwise it marks the task, returns to a panic's handler, and goes on to a halt's record.

@ The fixed bank's panic handler (record_store's `unit-panic` handler) calls this first; it returns on a task's
@ first entry (masked in a handler) and masks and spins on a re-entry. Stack: 8 bytes, pushed masked.
.section .text.rb_menu_engine_unit_halt,"ax",%progbits
.balign 4
.global rb_unit_panic_enter
.type rb_unit_panic_enter,%function
rb_unit_panic_enter:
    mov     r12, #1
    b       .Lrb_unit_terminal
.size rb_unit_panic_enter, .-rb_unit_panic_enter

@ r0 = UnitEntry, r1 = HaltClass, r2 = argument (menu_engine::halt). After the terminal entry, a task's first entry
@ keeps the first halt in rb_unit_halt_record (entry, written last, is never 0) and counts later ones, passes the
@ traced rb_unit_halt_site and stops in rb_unit_park (adapter/mod.rs), which parks the task in the kernel or masks
@ and spins. A re-entry counts one more on the record of the task's first entry (halt or panic) and masks and
@ spins, calling nothing. Stack: 8 bytes until rb_unit_park, pushed masked.
.global rb_unit_halt
.type rb_unit_halt,%function
rb_unit_halt:
    mov     r12, #0
.Lrb_unit_terminal:
    mrs     r3, cpsr
    cpsid   if
    push    {r4, r5}
    and     r4, r3, #0x9f
    cmp     r4, #0x13
    bne     1f
    add     r4, sp, #8
    sub     r4, r4, #0x70000000
    cmp     r4, #0x2000
    msrhi   cpsr_c, r3
1:
    mrc     p14, 0, r5, c2, c0, 0
    movw    r4, #0x4003
    subs    r5, r5, r4
    movne   r5, #1
    movw    r4, #:lower16:rb_unit_terminal
    movt    r4, #:upper16:rb_unit_terminal
    mov     r3, #1
    strb    r3, [r4, r5]
    add     r4, r4, r5, lsl #2
    cmp     r5, #0
    movweq  r3, #0x4760
    movteq  r3, #0x4005
    movwne  r3, #0x4720
    movtne  r3, #0x400e
    ldr     r3, [r3]
    ldr     r5, [r4, #4]
    eor     r5, r5, r3
    cmp     r3, #0
    cmpne   r5, #2
    blo     .Lrb_unit_reentered
    orr     r3, r3, r12
    str     r3, [r4, #4]
    pop     {r4, r5}
    cmp     r12, #0
    bxne    lr
    movw    r12, #:lower16:rb_unit_halt_record
    movt    r12, #:upper16:rb_unit_halt_record
    ldr     r3, [r12, #4]
    cmp     r3, #0
    bne     .Lrb_unit_again
    str     r1, [r12, #8]
    str     r2, [r12, #12]
    str     lr, [r12, #16]
    str     r0, [r12, #4]
    b       rb_unit_halt_site
.Lrb_unit_again:
    ldr     r3, [r12, #20]
    adds    r3, r3, #1
    strne   r3, [r12, #20]
.global rb_unit_halt_site
rb_unit_halt_site:
    nop
    b       rb_unit_park
@ r5 = the kind of the re-entering task's first entry: 0 halt, 1 panic.
.Lrb_unit_reentered:
    cmp     r5, #0
    movweq  r12, #:lower16:rb_unit_halt_record
    movteq  r12, #:upper16:rb_unit_halt_record
    movwne  r12, #:lower16:rb_unit_panic_record
    movtne  r12, #:upper16:rb_unit_panic_record
    ldr     r3, [r12, #20]
    adds    r3, r3, #1
    strne   r3, [r12, #20]
    cpsid   if
1:
    b       1b
.size rb_unit_halt, .-rb_unit_halt

@ r0 = the panic's core::panic::Location address (0xffffffff without a location), r1 = line, r2 = column; after
@ rb_unit_panic_enter. Keeps the first panic in rb_unit_panic_record (the location, written last, is never 0) and
@ counts later ones, then stops in rb_unit_park. No stack.
.global rb_unit_panic
.type rb_unit_panic,%function
rb_unit_panic:
    movw    r12, #:lower16:rb_unit_panic_record
    movt    r12, #:upper16:rb_unit_panic_record
    ldr     r3, [r12, #4]
    cmp     r3, #0
    bne     .Lrb_unit_panic_again
    str     r1, [r12, #8]
    str     r2, [r12, #12]
    str     lr, [r12, #16]
    str     r0, [r12, #4]
    b       rb_unit_park
.Lrb_unit_panic_again:
    ldr     r3, [r12, #20]
    adds    r3, r3, #1
    strne   r3, [r12, #20]
    b       rb_unit_park
.size rb_unit_panic, .-rb_unit_panic

@ Magic `RBHL`; the first halt's entry, class, argument and caller lr; the count of halts after it (saturating).
.section .data.rb_menu_engine_unit_halt_record,"aw",%progbits
.balign 4
.global rb_unit_halt_record
.type rb_unit_halt_record,%object
rb_unit_halt_record:
    .word   0x4c484252
    .word   0, 0, 0, 0, 0
.size rb_unit_halt_record, .-rb_unit_halt_record

@ Magic `RBPN`; the first panic's core::panic::Location address, line, column and the handler's return address into
@ rb_unit_panic; the count of panics after it (saturating).
.section .data.rb_menu_engine_unit_panic_record,"aw",%progbits
.balign 4
.global rb_unit_panic_record
.type rb_unit_panic_record,%object
rb_unit_panic_record:
    .word   0x4e504252
    .word   0, 0, 0, 0, 0
.size rb_unit_panic_record, .-rb_unit_panic_record

@ The fix's terminal state. rb_unit_terminal: byte 0 core 0, byte 1 core 1, set by every terminal entry and never
@ cleared; the modal dispatch stub parks its caller when the word is nonzero. rb_unit_terminal_mark: per core, the
@ running task record of the last task that entered the terminal path, bit 0 = 1 when that entry was a panic.
.section .data.rb_menu_engine_unit_terminal,"aw",%progbits
.balign 4
.global rb_unit_terminal
.type rb_unit_terminal,%object
rb_unit_terminal:
    .word   0
.size rb_unit_terminal, .-rb_unit_terminal
.global rb_unit_terminal_mark
.type rb_unit_terminal_mark,%object
rb_unit_terminal_mark:
    .word   0, 0
.size rb_unit_terminal_mark, .-rb_unit_terminal_mark
