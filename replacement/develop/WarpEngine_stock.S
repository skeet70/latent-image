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

service xm1_warp_barrier, 0x00042634
service xm1_warp_kernel_diagnostic, 0x000422d8
service xm1_pipeline_image_route_request, 0x006499d0
service xm1_pipeline_image_route_acquire, 0x00649c4c
service xm1_pipeline_image_route_release, 0x00649ddc
