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

service xm1_pipeline_order_state, 0x00e87ad4
service xm1_pipeline_order_stock_conditions, 0x00e804c0
service xm1_pipeline_order_start, 0x00e843d4
