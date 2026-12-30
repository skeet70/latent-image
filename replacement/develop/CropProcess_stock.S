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

service xm1_pipeline_image_copy_reset, 0x0068d954
service xm1_pipeline_image_copy_cache_flush, 0x00042634
.section .note.GNU-stack,"",%progbits
