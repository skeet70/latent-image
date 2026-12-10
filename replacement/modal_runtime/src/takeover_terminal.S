.syntax unified
.arm
@ The fixed bank's modal dispatch entry: the published branch at 0x00bfb028 lands here for every machine id. Once
@ any core has entered the unit's terminal path (rb_unit_terminal nonzero, menu_engine/adapter/entry.S) the caller
@ parks in rb_unit_park under the halt's conditions instead of dispatching; it never returns a status to stock. The
@ no-halt path costs five instructions before the dispatcher's branch: movw, movt, ldr, cmp and the untaken bne.
.section .text.rb_modal_entry,"ax",%progbits
.balign 4
.global rb_modal_entry
.type rb_modal_entry,%function
rb_modal_entry:
    movw    r12, #:lower16:rb_unit_terminal
    movt    r12, #:upper16:rb_unit_terminal
    ldr     r12, [r12]
    cmp     r12, #0
    bne     rb_unit_park
    b       rb_modal_dispatch
.size rb_modal_entry, .-rb_modal_entry
