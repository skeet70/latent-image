@ Branch targets of the patched stock record, at the offsets `recovery/SdRamImage.hs` patches in.
    .syntax unified
    .arm
    .section .text.entry, "ax", %progbits
    .global xm1_record_failure_entry
    .type xm1_record_failure_entry, %function
xm1_record_failure_entry:
    b xm1_record_nand_setup_failed
    b xm1_record_block_scan_failed
    b xm1_record_trailer_failed
    b xm1_record_image_step_failed
    @ Replaces the back-edge at 0x2028. r0-r3, r12 and lr are dead at 0x202c, which pops lr's saved copy.
    bl xm1_record_wait_for_peer
    b xm1_record_wait_done
    b xm1_record_meeting_missed
    b xm1_record_first_task_missing
    .size xm1_record_failure_entry, . - xm1_record_failure_entry

    .section .note.GNU-stack, "", %progbits
