.syntax unified
.arm

.section .startup_receipt_text, "ax", %progbits

.macro entry name
.global \name
.type \name, %function
\name:
.endm

.macro end name
.size \name, . - \name
.endm

.macro publish phase
    mov r3, #\phase
    dmb ish
    str r3, [r12]
.endm

entry xm1_receipt_init_enter
    ldr r12, =xm1_init_lane_uncached
    ldr r3, =0x400c0800
    ldr r3, [r3]
    str r3, [r12, #8]
    publish 1
    push {r11, lr}
    b init_after_push
end xm1_receipt_init_enter

entry xm1_receipt_init_command7
    ldr r12, =xm1_init_lane_uncached
    str r0, [r12, #12]
    publish 2
    b init_check_settings
end xm1_receipt_init_command7

.macro checked ordinal, stage
entry xm1_receipt_init_check\ordinal
    mov r2, #\stage
    b .Lchecked
end xm1_receipt_init_check\ordinal
.endm
checked 1, 3
checked 2, 5
checked 3, 6
checked 4, 7
checked 5, 8
checked 6, 9
checked 7, 10
checked 8, 12
checked 9, 13
checked 10, 14
checked 11, 15

.Lchecked:
    ldr r12, =xm1_init_lane_uncached
    cmp r0, #0
    orrne r2, r2, #0x80000000
    strne r0, [r12, #24]
    dmb ish
    str r2, [r12]
    bx lr

entry xm1_receipt_init_settings
    ldr r12, =xm1_init_lane_uncached
    str r0, [r12, #16]
    publish 4
    movw r0, #0x4a8c
    b init_after_settings
end xm1_receipt_init_settings

entry xm1_receipt_init_task43
    ldr r12, =xm1_init_lane_uncached
    str r0, [r12, #20]
    publish 11
    b init_next_constructor
end xm1_receipt_init_task43

entry xm1_receipt_init_leave
    ldr r12, =xm1_init_lane_uncached
    str r0, [r12, #28]
    publish 16
    pop {r11, pc}
end xm1_receipt_init_leave

entry xm1_receipt_ui_enter
    ldr r12, =xm1_ui_lane_uncached
    publish 1
    b ui_after_entry_marker
end xm1_receipt_ui_enter

entry xm1_receipt_ui_av
    ldr r12, =xm1_ui_lane_uncached
    str r0, [r12, #4]
    publish 2
    cmp r0, #0
    b ui_after_av_compare
end xm1_receipt_ui_av

entry xm1_receipt_ui_controller
    ldr r12, =xm1_ui_lane_uncached
    publish 3
    b ui_after_controller_marker
end xm1_receipt_ui_controller

entry xm1_receipt_ui_issue
    mrs r3, apsr
    ldr r12, =xm1_ui_lane_uncached
    ldr r1, [r12, #8]
    cmp r1, #128
    beq .Lissue_end
    cmp r1, #0
    ldreq r2, =0x400c0800
    ldreq r2, [r2]
    streq r2, [r12, #12]
    add r1, r1, #1
    dmb ish
    str r1, [r12, #8]
.Lissue_end:
    msr apsr_nzcvq, r3
    b ui_normal_receive
end xm1_receipt_ui_issue

entry xm1_receipt_ui_received
    mrs r3, apsr
    ldr r12, =xm1_ui_lane_uncached
    ldr r1, [r12, #8]
    cmp r1, #128
    beq .Lreceive_end
    cmp r1, #1
    bne .Lreceive_publish
    str r0, [r12, #16]
    cmp r0, #0
    bne .Lreceive_publish
    ldr r2, =0x944580
    ldr r2, [r2]
    str r2, [r12, #20]
    ldr r2, =0x944584
    ldr r2, [r2]
    str r2, [r12, #24]
.Lreceive_publish:
    add r1, r1, #1
    dmb ish
    str r1, [r12, #8]
.Lreceive_end:
    msr apsr_nzcvq, r3
    b ui_after_receive_marker
end xm1_receipt_ui_received

entry xm1_receipt_ui_pumped
    mrs r3, apsr
    ldr r12, =xm1_ui_lane_uncached
    ldr r1, [r12, #8]
    cmp r1, #2
    bne .Lpump_end
    ldr r1, [r12]
    cmp r1, #3
    bne .Lpump_end
    str r0, [r12, #28]
    mov r1, #4
    dmb ish
    str r1, [r12]
.Lpump_end:
    msr apsr_nzcvq, r3
    b ui_after_pump_marker
end xm1_receipt_ui_pumped

.ltorg

.section .startup_receipt_data, "aw", %progbits
.balign 32
.global XM1_STARTUP_RECEIPT
.type XM1_STARTUP_RECEIPT, %object
XM1_STARTUP_RECEIPT:
    .word 0, 1, 0, 0, 0, 0, 0, 0
    .zero 32
.size XM1_STARTUP_RECEIPT, . - XM1_STARTUP_RECEIPT
