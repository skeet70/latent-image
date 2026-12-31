.syntax unified
.arm

.macro retained name, address
.global \name
.type \name, %function
.set \name, \address
.endm

#ifdef XM1_PLAYBACK_TRACE
.macro observed name, address
.section .text.\name,"ax",%progbits
.balign 4
.global \name
.type \name, %function
\name:
    push {r0-r4, lr}
    ldr r4, =\address
    mov r0, r4
    mov r1, lr
    bl xm1_jpeg_retained_enter
    ldmia sp, {r0-r3}
    blx r4
    str r0, [sp]
    mov r1, r0
    mov r0, r4
    bl xm1_jpeg_retained_return
    pop {r0-r4, pc}
.size \name, . - \name
.ltorg
.endm
#else
.macro observed name, address
retained \name, \address
.endm
#endif

observed xm1_playback_retained_dispatch, 0x011e8bf8
observed xm1_power_output_route_set_requested_level, 0x0064982c
observed xm1_scanout_mode_preset, 0x006d1294
observed xm1_jpeg_wait, 0x00724b68
observed xm1_jpeg_signal, 0x00724c00
observed xm1_jpeg_resource_acquire, 0x0065a3cc
observed xm1_jpeg_resource_release, 0x0065a424
observed xm1_jpeg_publish_restart, 0x0065aa44
observed xm1_jpeg_interrupt_acquire, 0x0064e918
observed xm1_jpeg_interrupt_release, 0x0064eb20
observed xm1_jpeg_cache, 0x00042634
observed xm1_jpeg_critical_enter, 0x007235d8
observed xm1_jpeg_critical_leave, 0x007236b0
observed xm1_jpeg_timer_start, 0x0069b328
observed xm1_jpeg_timer_cancel, 0x0069b7a4
observed xm1_jpeg_task_notify, 0x00724558
observed xm1_jpeg_current_wait, 0x007243a8
observed xm1_jpeg_current_retain, 0x007246f0
retained memcpy, 0x0089d908
retained memmove, 0x0089d908
retained __aeabi_memcpy, 0x0089d908
retained __aeabi_memcpy4, 0x0089d908
retained __aeabi_memcpy8, 0x0089d908
retained __aeabi_memmove, 0x0089d908
retained __aeabi_memmove4, 0x0089d908
retained __aeabi_memmove8, 0x0089d908

@ A link that places the word for all drivers overrides this one.
.section .data.xm1_lost_devices,"aw",%progbits
.balign 4
.weak xm1_lost_devices
.type xm1_lost_devices, %object
xm1_lost_devices:
    .word 0
.size xm1_lost_devices, . - xm1_lost_devices
