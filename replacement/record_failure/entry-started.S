@ Behind the words of `entry.S`: two for loader A's start (`loader_start`), then the targets of both records' exception
@ vectors.
    .syntax unified
    .arm
    .section .text.entry_started, "ax", %progbits
    .global xm1_record_start_entry
    .type xm1_record_start_entry, %function
xm1_record_start_entry:
    b xm1_record_meeting_missed
    b xm1_record_first_task_missing
    b record_undefined_0
    b record_prefetch_0
    b record_data_0
    b record_reserved_0
    b record_undefined_1
    b record_prefetch_1
    b record_data_1
    b record_reserved_1
    .size xm1_record_start_entry, . - xm1_record_start_entry

    .macro record_exception name, class, back, core
\name:
    sub lr, lr, #\back
    movw r1, #0x800 + 0x100 * \class + 0x1000 * \core
    b record_exception
    .endm

    .irp core, 0, 1
    record_exception record_undefined_\core, 1, 4, \core
    record_exception record_prefetch_\core, 3, 4, \core
    record_exception record_data_\core, 4, 8, \core
    record_exception record_reserved_\core, 5, 0, \core
    .endr

    @ Leaves the fault frame in the core's cell (`RECORD_FAULTS`). r1 is its code word. The records run in SVC mode.
record_exception:
    mrs r0, spsr
    tst r0, #0x20
    orrne lr, lr, #1
    mov r2, lr
    cpsid if, #0x13
    mov r3, lr
    movw r0, #0x6fe0
    movt r0, #0x4000
    tst r1, #0x1000
    addne r0, r0, #0x10
    stm r0, {r1, r2, r3}
    dsb sy
    bne .
    movw sp, #0x6fe0
    b xm1_record_fault

    .section .note.GNU-stack, "", %progbits
