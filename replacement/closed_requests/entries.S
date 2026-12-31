.syntax unified
.arm

@ `address` is the section's place in closed-requests.ld. Each entry passes its own address and its caller.
.macro search address
    .section .entry.\address,"ax",%progbits
    sub r1, pc, #8
    mov r2, lr
    b xm1_refuse_search
.endm

@ `answer` is the register that holds the callback for the request's outcome.
.macro network address, answer
    .section .entry.\address,"ax",%progbits
    mov r0, \answer
    sub r1, pc, #12
    mov r2, lr
    b xm1_refuse_network
.endm

.macro other address, refusal
    .section .entry.\address,"ax",%progbits
    sub r0, pc, #8
    mov r1, lr
    b \refusal
.endm

    search 1274640
    search 127465c
    search 1274678
    search 1274694
    search 12746b0
    search 12746cc
    search 12746e8

    network 13eac20, r1
    network 13eacb0, r0
    network 13ead1c, r3
    network 13eadf8, r0
    network 13eae64, r0
    network 13eaed0, r0
    network 13eaf3c, r0
    network 13eafa8, r1
    network 13eb030, r0
    network 13eb09c, r1
    network 13eb13c, r1
    network 13eb1d8, r2
    network 13eb3e8, r1
    network 13ed86c, r1
    network 13ed68c, r2
    network 13eb4b4, r0
    network 13ed5fc, r1
    network 13ed7c4, r3

    other dbd404, xm1_refuse_service
    other dbd458, xm1_refuse_service
    other dbd5e8, xm1_refuse_service
    other dbd7b8, xm1_refuse_service
    other dbd8bc, xm1_refuse_service
    other dbdc7c, xm1_refuse_service
    other dbd124, xm1_refuse_service
    other dbdfbc, xm1_refuse_service
    other dbe0d0, xm1_refuse_service

    other 1406204, xm1_refuse_key_check
