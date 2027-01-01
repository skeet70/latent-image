@ The dispatcher's call in the receive loop of task 4.
.syntax unified
.arm
.section .text.playback_task_call,"ax",%progbits
    bl xm1_playback_task_dispatch
