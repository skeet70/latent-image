.syntax unified
.arm
.section .order_entry,"ax",%progbits
.global picture_order_entry
.type picture_order_entry,%function
picture_order_entry:
    b xm1_pipeline_image_order_picture
.size picture_order_entry, .-picture_order_entry
