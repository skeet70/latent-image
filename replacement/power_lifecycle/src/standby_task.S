.syntax unified
.arm
.arch armv7-a
.section .text.xm1_power_services_native,"ax",%progbits
.align 2
.global xm1_power_standby_task
.type xm1_power_standby_task,%function
xm1_power_standby_task:
    push {r4,r5,r6,r11,lr}
    add r11,sp,#16
    sub sp,sp,#12
1:
    mov r0,#1
    sub r1,r11,#24
    mvn r2,#0
    bl xm1_power_wait_current_any
    ldr r3,[r11,#-24]
    cmp r3,#1
    bne 1b
    bl xm1_power_save_irq
    mov r6,r0
    bl xm1_power_whole_cache
    mov r0,#4
    bl xm1_power_cache_disable
    mov r0,#0x1000
    bl xm1_power_cache_disable
    ldr r4,=0xfffb4080
    ldm r4,{r0,r1,r2,r12}
    mvn r3,#0
    str r3,[r4,#0x20]
    str r3,[r4,#0x24]
    str r3,[r4,#0x28]
    str r3,[r4,#0x2c]
    mov r5,#0x01000000
    str r5,[r4,#12]
    wfi
    str r5,[r4,#0x2c]
    stm r4,{r0,r1,r2,r12}
    mov r0,r6
    bl xm1_power_restore_irq
    mov r0,#0x1000
    bl xm1_power_cache_enable
    mov r0,#4
    bl xm1_power_cache_enable
    b 1b
.size xm1_power_standby_task,.-xm1_power_standby_task
