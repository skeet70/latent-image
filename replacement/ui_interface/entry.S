.syntax unified
.arm

@ Published at the frame step 0x6d7920 and at the application task's receives 0xc23214 and 0xc22fe0. The memory protection closes the
@ unit's place until stock has loaded its images, and both may run before that.
.macro hook name, target
.global \name
.type \name,%function
\name:
    ldr pc, \target
@ The stage writes the parent's function, the interface task the unit's.
.global \target
\target:
    .word 0
.size \name, .-\name
.endm
.section .hook,"aw",%progbits
.balign 4
hook xm1_ui_frame_hook, xm1_ui_frame_step
hook xm1_ui_receive_hook, xm1_ui_application_step

@ A frame the owned screens do not answer goes to the parent image's step.
.section .text.xm1_ui_frame_entry,"ax",%progbits
.balign 4
.global xm1_ui_frame_entry
.type xm1_ui_frame_entry,%function
xm1_ui_frame_entry:
    push {r4, lr}
    bl xm1_ui_frame
    cmp r0, #0
    movne r0, #0
    popne {r4, pc}
    ldr r12, xm1_ui_parent_frame_step
    blx r12
    mov r4, r0
    bl xm1_ui_stock_frame_done
    mov r0, r4
    pop {r4, pc}
@ The stage writes the target of the branch it replaces.
.global xm1_ui_parent_frame_step
xm1_ui_parent_frame_step:
    .word 0
.size xm1_ui_frame_entry, .-xm1_ui_frame_entry

@ The receive that the parent image gives its application task.
.section .text.xm1_parent_application_receive,"ax",%progbits
.balign 4
.global xm1_parent_application_receive
.type xm1_parent_application_receive,%function
xm1_parent_application_receive:
    ldr pc, xm1_ui_parent_receive
@ The stage writes the target of the call it replaces.
.global xm1_ui_parent_receive
xm1_ui_parent_receive:
    .word 0
.size xm1_parent_application_receive, .-xm1_parent_application_receive

@ The stage writes 1 when the parent image can take a picture.
.section .rodata.xm1_ui_takes_pictures,"a",%progbits
.balign 4
.global xm1_ui_takes_pictures
.type xm1_ui_takes_pictures,%object
xm1_ui_takes_pictures:
    .word 0
.size xm1_ui_takes_pictures, .-xm1_ui_takes_pictures
