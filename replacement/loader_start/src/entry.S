    .syntax unified
    .arm

    .macro address register, value
    movw \register, #:lower16:(\value)
    movt \register, #:upper16:(\value)
    .endm

    .macro entry name, section
    .section .text.loader_\section, "ax", %progbits
    .global xm1_loader_\name
    .type xm1_loader_\name, %function
xm1_loader_\name:
    .endm

    @ Image 4's install reads the interface table's address at +0x10.
    .section .text.loader_header, "a", %progbits
    .word 0, {image}, {data} - {image} - 0x40000000, xm1_loader_entry, {data}, 0, 0, 0xaaaaffff

    @ r0 is the phase routine, on the boot record's stack.
    entry entry, entry
    mov r5, r0
    .if {primary}
    address r1, {lamp}
    mov r2, #{lit}
    str r2, [r1]
    address r1, {level}
    mov r2, #1
    str r2, [r1]
    str r2, [r1, #4]
    address r1, {lens_power}
    ldr r3, [r1]
    address r1, {page}
    str r2, [r1]
    str r3, [r1, #{copy}]
    mov r2, #0
    str r2, [r1, #{arrived}]
    .else
    address r1, {page}
    mov r2, #1
    str r2, [r1, #{step}]
    .endif
    adr r1, 2f
    address r2, {vectors} + 0x24
1:  ldr r3, [r1], #4
    str r3, [r2], #4
    tst r2, #0x40
    beq 1b
    dsb sy
    address r0, {data} + 0x15174
    movw r1, #0x80c
    bl xm1_loader_clear
    address r4, {data} + 0x15980
    mov sp, r4
    address r0, {data}
    address r1, 0x15174
    bl xm1_loader_clear
    mov r0, r5
    b xm1_loader_start
    @ The vector slots 0x24 to 0x3c.
2:  .word xm1_vector_undefined, xm1_vector_svc, xm1_loader_prefetch, xm1_loader_data
    .word xm1_vector_reserved, xm1_vector_irq, xm1_vector_fiq

    .macro abort name, back, kind
    entry \name, aborts
    sub lr, lr, #\back
    push {{r12, lr}}
    mrs lr, spsr
    push {{r0-r11, r12, lr}}
    mov r0, #\kind
    mov r1, sp
    b xm1_loader_fault
    .endm
    abort prefetch, 4, 3
    abort data, 8, 4

    @ The witness's hook replaces the last word.
    entry tick, tick
    push {{r11, lr}}
    address r3, {data} + 0x104
    ldr r3, [r3]
    blx r3
    .if {primary}
    address r3, 0x400c0800
    ldr r2, [r3]
    add r2, r2, #1
    str r2, [r3]
    mov r0, #0
    .else
    mov r0, #1
    .endif
    .rept (0x34 - (. - xm1_loader_tick)) / 4
    nop
    .endr
    .global xm1_loader_tick_hook
xm1_loader_tick_hook:
    pop {{r11, pc}}

    @ r0 is the exception's kind, r1 the vector's frame. The witness's hook replaces the call of the log and reads the
    @ kind in r5.
    entry fault, fault
    push {{r4, r5, r11, lr}}
    mov r5, r0
    mov r4, r1
    address r12, {data} + 0x1638
    str r0, [r12], #4
    mov r2, #64
1:  subs r2, r2, #4
    ldr r3, [r1], #4
    str r3, [r12], #4
    bne 1b
    mov r0, r5
    ldr r1, [r4, #0x3c]
    .rept (0x48 - (. - xm1_loader_fault)) / 4
    nop
    .endr
    .global xm1_loader_fault_hook
xm1_loader_fault_hook:
    bl xm1_stock_log
    address r3, {data} + 0x1634
    ldr r3, [r3]
    cmp r3, #0
    movne r0, r5
    ldrne r1, [r4, #0x3c]
    blxne r3
    address r3, {data} + 0x162c
    ldr r3, [r3]
    cmp r3, #0
    beq 2f
    mov sp, r4
    pop {{r0-r11, r12, lr}}
    pop {{r12, lr}}
    movs pc, lr
2:  bl xm1_stock_power_switch
    cmp r0, #0
    beq 2b
    bl xm1_stock_halt
    b .

    entry mask_save, mask
    b 1f
    nop
    entry mask_restore, mask
    b 2f
    .section .text.loader_mask_bodies, "ax", %progbits
1:  mrs r1, cpsr
    and r0, r1, #0x80
    cpsid i
    bx lr
2:  and r0, r0, #0x80
    mrs r1, cpsr
    bic r1, r1, #0x80
    orr r1, r1, r0
    msr CPSR_c, r1
    mov r0, #0x80
    bx lr

    entry identity, identity
    mrc p14, 0, r1, c2, c0, 0
    movw r2, #0x4003
    subs r0, r1, r2
    movne r0, #1
    bx lr

    entry unhandled, unhandled
    bx lr

    @ r0 is the start, r1 the length in bytes.
    entry clear, clear
    push {{lr}}
    mov r2, #0
    mov r3, #0
    mov r12, #0
    mov lr, #0
1:  subs r1, r1, #16
    stmhs r0!, {{r2, r3, r12, lr}}
    bhs 1b
    add r1, r1, #16
2:  subs r1, r1, #4
    strhs r2, [r0], #4
    bhs 2b
    pop {{pc}}

    @ Image versions, then the table lengths.
    .section .text.loader_settings, "a", %progbits
    .word 0x02000100, 0x03000100, 0x02000100, 0x00000100
    .word 122, 1, 250, 120, 120, 120, 64, 64, 1, 0xffffffff, 0
    .if {primary}
    .word 0
    .endif
