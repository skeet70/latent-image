    .syntax unified
    .arm

    .equ TICK_MS, 10
    @ The messages waiting in Task 43's queue, which holds 48 (`xm1_rtos_layout`: domain A's queue 43).
    .equ QUEUE_43_COUNT, 0x4005a560

@ Each stock entry holds one branch to an A32 bridge in the image; the bridge's `ldr pc` enters the owned body in its
@ own instruction set. `xm1_root_create_task_bridge` is the target of the patched `bl` at 0xef8d1c.
    .macro bridge name, target
    .section .text.\name\()_bridge,"ax",%progbits
    .global \name\()_bridge
    .type \name\()_bridge,%function
    .p2align 2
\name\()_bridge:
    ldr pc, 1f
1:  .word \target
    .size \name\()_bridge, . - \name\()_bridge
    .endm

    .macro stock_entry name, target
    .section .text.\name,"ax",%progbits
    .global \name
    .type \name,%function
    .p2align 2
\name:
    b \name\()_bridge
    .size \name, . - \name
    bridge \name, \target
    .endm

    stock_entry xm1_saclac_dispatch_entry, xm1_saclac_dispatch
    stock_entry xm1_saclac_router_entry, xm1_saclac_router
    .section .text.xm1_saclac_driver_entry,"ax",%progbits
    .global xm1_saclac_driver_entry
    .type xm1_saclac_driver_entry,%function
    .p2align 2
xm1_saclac_driver_entry:
    b xm1_saclac_driver_bridge
    .size xm1_saclac_driver_entry, . - xm1_saclac_driver_entry

@ Task 43's owned entry. A Thumb data access may not fault on image 4's overlay window (its retry at 0x61c8a4 runs
@ A32), so the task sleeps a tick at a time until the last extent has loaded: 0x40a6c7e0 holds a base, 0x40a6c7e4 zero.
    .section .text.xm1_saclac_driver_bridge,"ax",%progbits
    .global xm1_saclac_driver_bridge
    .type xm1_saclac_driver_bridge,%function
    .p2align 2
xm1_saclac_driver_bridge:
    push {r0, r4, r5, lr}
    ldr r4, =XM1_ROOT_RECORD
    ldr r5, =0x40a6c7e0
    mov r0, #1
    str r0, [r4, #4]
1:  ldm r5, {r0, r1}
    cmp r0, #0
    beq 2f
    cmp r1, #0
    beq 3f
2:  ldr r0, [r4, #8]
    add r0, r0, #1
    str r0, [r4, #8]
    mov r0, #TICK_MS
    bl xm1_stock_sleep
    b 1b
3:  ldr r5, =QUEUE_43_COUNT
    ldr r0, [r5]
    str r0, [r4, #0x28]
    mov r0, #2
    str r0, [r4, #4]
    pop {r0, r4, r5, lr}
    ldr pc, =xm1_saclac_driver
    .ltorg
    .size xm1_saclac_driver_bridge, . - xm1_saclac_driver_bridge

    bridge xm1_root_create_task, xm1_saclac_create_task

@ `xm1_stock_sleep` for Thumb callers: r0 = milliseconds; the status in r0.
    .section .text.xm1_root_sleep,"ax",%progbits
    .global xm1_root_sleep
    .type xm1_root_sleep,%function
    .p2align 2
xm1_root_sleep:
    b xm1_stock_sleep
    .size xm1_root_sleep, . - xm1_root_sleep

@ r0 = `xm1_witness_panic::Unit`, r1 = line: the shared panic's `svc`, for Thumb callers. The stage checks the word.
    .section .text.xm1_root_fatal,"ax",%progbits
    .global xm1_root_fatal
    .type xm1_root_fatal,%function
    .p2align 2
xm1_root_fatal:
    svc #0x57544e
1:  b 1b
    .size xm1_root_fatal, . - xm1_root_fatal

@ Entries outside this link. The function type makes the linker switch instruction sets on a Thumb caller's branch; a
@ linker-script symbol has none.
    .macro placed name, address
    .global \name
    .type \name,%function
    .set \name, \address
    .endm

    placed xm1_kernel_console9, 0x00041a34
    placed xm1_kernel_critical_enter, 0x007235d8
    placed xm1_kernel_critical_exit, 0x007236b0
    placed xm1_kernel_running_task, 0x00723cb8
    placed xm1_root_task_delay, 0x00723ce8
    @ `xm1_off_panic` (`replacement/witness/src/off_stubs.rs`).
    placed xm1_root_switch_off, 0x00b28608
    placed __saclac_runtime_malloc, 0x0089cda4
    placed __saclac_runtime_create_task, 0x00725dd8
    @ Loader A's interrupt mask, core index and global lock, in their stock extents on every image (`rtos_own_first/k6-a.ld`).
    placed xm1_rtos_own_first_slot_164, 0x00041140
    placed xm1_rtos_own_first_slot_168, 0x00041164
    placed xm1_rtos_own_first_slot_1618, 0x000412bc
    placed xm1_rtos_global_lock_try, 0x000412cc
    placed xm1_rtos_global_lock_release, 0x000412e8
    placed xm1_rtos_global_lock_observe, 0x00041304
