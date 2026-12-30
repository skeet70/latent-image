.syntax unified
.arm

@ Published at the frame step 0x6d7920. A frame the test screen does not answer goes to the parent image's step.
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

@ Published at the key event entry 0x6a1c50 over its first instruction, which runs here for an event left to stock.
.section .text.xm1_ui_key_entry,"ax",%progbits
.balign 4
.global xm1_ui_key_entry
.type xm1_ui_key_entry,%function
xm1_ui_key_entry:
    push {r0, lr}
    bl xm1_ui_key
    cmp r0, #0
    pop {r0, lr}
    movne r0, #0
    bxne lr
    push {r4, r5, r11, lr}
    ldr pc, =0x6a1c54
.ltorg
.size xm1_ui_key_entry, .-xm1_ui_key_entry
