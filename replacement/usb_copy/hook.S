@ The dispatcher's call in the receive loop of task 36.
.syntax unified
.arm
.section .text.usb_dispatch_call,"ax",%progbits
    bl xm1_usb_dispatch
