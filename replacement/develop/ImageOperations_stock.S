.syntax unified
.arm

.macro endpoint name, address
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

endpoint xm1_pipeline_image_conversion_complete, 0x00da5edc
endpoint xm1_pipeline_image_conversion_finish_primary, 0x00da5f14
endpoint xm1_pipeline_image_conversion_finish_secondary, 0x00da5f24
endpoint xm1_pipeline_image_conversion_release, 0x00da5f4c
endpoint xm1_pipeline_image_conversion_begin, 0x00da5f5c
endpoint xm1_pipeline_image_conversion_configure, 0x00da5f88
endpoint xm1_pipeline_image_conversion_initialize, 0x00da6158
endpoint xm1_pipeline_image_conversion_wait, 0x00da6184
endpoint image_conversion_register_interrupt, 0x0064e918
endpoint xm1_pipeline_image_trace, 0x00042188
endpoint image_dma_acquire, 0x00665304
endpoint image_dma_release, 0x00665424
endpoint image_dma_configure, 0x00665ac4
endpoint image_dma_begin, 0x00665540
endpoint image_operation_divide_fault, 0x00043614
