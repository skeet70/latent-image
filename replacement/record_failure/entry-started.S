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
    b record_undefined
    b record_prefetch
    b record_data
    b record_reserved
    .size xm1_record_start_entry, . - xm1_record_start_entry

    .macro record_exception name, class, back
\name:
    sub lr, lr, #\back
    movw r1, #0x800 + 0x100 * \class
    b record_exception
    .endm

    record_exception record_undefined, 1, 4
    record_exception record_prefetch, 3, 4
    record_exception record_data, 4, 8
    record_exception record_reserved, 5, 0

    @ Leaves the fault frame in the core's cell (`RECORD_FAULTS`), the code word in r1 last. The records run in SVC mode.
record_exception:
    mrs r0, spsr
    tst r0, #0x20
    orrne lr, lr, #1
    mov r2, lr
    cpsid if, #0x13
    mov r3, lr
    movw r0, #0x6fe0
    movt r0, #0x4000
    mrc p14, 0, r4, c2, c0, 0
    movw r5, #0x4003
    cmp r4, r5
    addne r0, r0, #0x10
    addne r1, r1, #0x1000
    stmib r0, {r2, r3}
    dsb sy
    str r1, [r0]
    dsb sy
    bne .
    movw sp, #0x6fe0
    b xm1_record_fault

    .section .note.GNU-stack, "", %progbits
