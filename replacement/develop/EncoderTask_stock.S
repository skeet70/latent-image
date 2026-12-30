.syntax unified
.arm

.macro service name, address
.section .text.\name,"ax",%progbits
.balign 4
.global \name
.type \name,%function
\name:
    movw r12, #(\address & 0xffff)
    movt r12, #((\address >> 16) & 0xffff)
    bx r12
.size \name, .-\name
.endm

service xm1_encoder_cache, 0x00042634
service xm1_encoder_save_irq, 0x00042574
service xm1_encoder_restore_irq, 0x0004257c
.section .note.GNU-stack,"",%progbits
