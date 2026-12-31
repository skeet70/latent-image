@ The last call of stock's card scan.
.syntax unified
.arm
.section .text.next_name_scan_call,"ax",%progbits
    bl xm1_next_name_settle

.section .text.next_name_clear,"ax",%progbits
.global __aeabi_memclr4
.type __aeabi_memclr4,%function
.global __aeabi_memclr8
.type __aeabi_memclr8,%function
__aeabi_memclr4:
__aeabi_memclr8:
    mov r2, r1
    mov r1, #0
    b next_name_fill
