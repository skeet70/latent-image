.syntax unified
.arm

@ Stock calls these from the start on, when the unit's own place is still closed. Each word holds stock's function until the
@ application task puts the unit's there.
.section .switches,"ax",%progbits
.balign 4
.macro switch name
.global xm1_settings_switch_\name
xm1_settings_switch_\name:
    ldr pc, xm1_settings_to_\name
.global xm1_settings_to_\name
xm1_settings_to_\name:
    .word xm1_stock_\name
.endm
    switch set_outer
    switch restore_named
    switch restore_previous
    switch idle

@ In place of the application loop's receive.
.global xm1_settings_gate
.type xm1_settings_gate,%function
xm1_settings_gate:
    ldr r12, xm1_settings_extent_done
    ldr r12, [r12]
    cmp r12, #0
    ldrne pc, xm1_settings_open
    ldr pc, xm1_settings_parent_receive
xm1_settings_extent_done:
    .word xm1_stock_extent_done
xm1_settings_open:
    .word xm1_settings_receive
@ The stage writes the target of the call it replaces.
.global xm1_settings_parent_receive
xm1_settings_parent_receive:
    .word 0

@ In place of the media task's idle function, which runs after each request. The request's header is at r11 - 32.
.section .text.xm1_settings_after_request,"ax",%progbits
.balign 4
.global xm1_settings_after_request
.type xm1_settings_after_request,%function
xm1_settings_after_request:
    push {r4, lr}
    sub r0, r11, #32
    bl xm1_settings_media
    pop {r4, lr}
    ldr pc, xm1_settings_idle
xm1_settings_idle:
    .word xm1_stock_idle
.size xm1_settings_after_request, .-xm1_settings_after_request
