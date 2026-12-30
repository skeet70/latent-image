.syntax unified
.arm

.section .text.xm1_root_telemetry, "ax", %progbits
.global xm1_root_telemetry
.type xm1_root_telemetry, %function
xm1_root_telemetry:
    push {r0, lr}
    bl xm1_root_trace_prepare
    pop {r0, lr}
    b xm1_root_task
.size xm1_root_telemetry, . - xm1_root_telemetry

/* The entry words name the retained target and its actual A32 continuation. */
.macro traced_service name, site
.section .text.__wrap_\name, "ax", %progbits
.global __wrap_\name
.type __wrap_\name, %function
__wrap_\name:
    push {r4, lr}
    push {r0-r3}
    mov r0, #\site
    ldr r4, =\name
    mov r1, r4
    adr r2, .Lreturned\@
    bl xm1_root_trace_enter
    pop {r0-r3}
    bl \name
.Lreturned\@:
    mov r2, r0
    mov r1, r4
    mov r4, r0
    mov r0, #\site
    bl xm1_root_trace_return
    mov r0, r4
    pop {r4, pc}
.size __wrap_\name, . - __wrap_\name
.ltorg
.endm
