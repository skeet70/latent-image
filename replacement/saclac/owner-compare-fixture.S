.syntax unified
.arm

.macro return_three name
.section .text.\name,"ax",%progbits
.global \name
.type \name,%function
\name:
    mov r0, #3
    bx lr
.size \name, .-\name
.endm

return_three initialize
return_three initialize_alias

.section .text.dispatch,"ax",%progbits
.global dispatch
.type dispatch,%function
dispatch:
    push {lr}
    bl initialize
    pop {pc}
.size dispatch, .-dispatch
