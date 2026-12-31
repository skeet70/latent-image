.syntax unified
.arm
/* 0xe77888 from its second instruction on; its first word holds the branch to xm1_develop_files_ended. */
.section .text.xm1_develop_files_ended_stock,"ax",%progbits
.global xm1_develop_files_ended_stock
.type xm1_develop_files_ended_stock,%function
xm1_develop_files_ended_stock:
    push {r4, r5, fp, lr}
    ldr pc, =0xe7788c
.ltorg
.size xm1_develop_files_ended_stock, .-xm1_develop_files_ended_stock

.section .report,"awx",%progbits
.global xm1_develop_picture_report
xm1_develop_picture_report:
    .word 0, 0, 0, 0
.global xm1_develop_picture_result
.type xm1_develop_picture_result,%function
xm1_develop_picture_result:
    ldr r0, [pc, #-24]
    bx lr
.size xm1_develop_picture_result, .-xm1_develop_picture_result
    b xm1_develop_picture_room
    .word 0
.global xm1_develop_picture_lines
xm1_develop_picture_lines:
    .zero 96
