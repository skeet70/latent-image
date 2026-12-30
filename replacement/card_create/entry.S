.syntax unified
.arm
.section .text.create_open_branch,"ax",%progbits
    b xm1_create_open

.section .text.create_search_calls,"ax",%progbits
    bl xm1_create_search_fat

.section .text.create_search_calls_exfat,"ax",%progbits
    bl xm1_create_search_exfat

@ The instruction the branch at 0x701634 replaces, then stock's open.
.section .text.create_stock_open,"ax",%progbits
.global create_stock_open
.type create_stock_open,%function
create_stock_open:
    push {r4, r5, r6, r7, r8, r9, r10, r11, lr}
    b create_stock_open_rest
.size create_stock_open, .-create_stock_open
