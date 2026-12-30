.syntax unified
.arm
.section .text.image_pixels_endpoints,"ax",%progbits
.macro endpoint name, address
.global \name
.type \name,%function
\name:
    movw r12, #(\address & 0xffff)
    movt r12, #((\address >> 16) & 0xffff)
    bx r12
.size \name, .-\name
.endm
endpoint image_pixels_cache, 0x00eb0d04
endpoint image_pixels_arithmetic_fault, 0x00043614
