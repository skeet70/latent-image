    .syntax unified
    .arm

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
    stock_entry xm1_saclac_driver_entry, xm1_saclac_driver
    bridge xm1_root_create_task, xm1_saclac_create_task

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
    placed __saclac_runtime_malloc, 0x0089cda4
    placed __saclac_runtime_create_task, 0x00725dd8
    placed xm1_stock_adjustment_byte, 0x0069f8fc
    placed xm1_stock_trace, 0x0072872c
    placed xm1_stock_current_task, 0x00723cb8
    placed xm1_stock_post, 0x0072503c
    @ Loader A's interrupt mask, core index and global lock, in their stock extents on every image (`rtos_own_first/k6-a.ld`).
    placed xm1_rtos_own_first_slot_164, 0x00041140
    placed xm1_rtos_own_first_slot_168, 0x00041164
    placed xm1_rtos_own_first_slot_1618, 0x000412bc
    placed xm1_rtos_global_lock_try, 0x000412cc
    placed xm1_rtos_global_lock_release, 0x000412e8
    placed xm1_rtos_global_lock_observe, 0x00041304
