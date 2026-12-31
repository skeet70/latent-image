@ Loader A's start (`loader_start`) enters here, behind the words of `entry.S`.
    .syntax unified
    .arm
    .section .text.entry_started, "ax", %progbits
    .global xm1_record_start_entry
    .type xm1_record_start_entry, %function
xm1_record_start_entry:
    b xm1_record_meeting_missed
    b xm1_record_first_task_missing
    .size xm1_record_start_entry, . - xm1_record_start_entry

    .section .note.GNU-stack, "", %progbits
