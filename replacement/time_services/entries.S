/* The stock entries retained code calls, one branch each. */
.syntax unified
.arch armv7-r
.arm

.macro entry address, target
  .section .entry.\address, "ax", %progbits
  .global xm1_time_entry_\address
  .type xm1_time_entry_\address, %function
xm1_time_entry_\address:
  b \target
  .size xm1_time_entry_\address, . - xm1_time_entry_\address
.endm

entry 64e918, xm1_time_attach
entry 64eb20, xm1_time_release
entry 69b1a0, xm1_time_initialize
entry 69b228, xm1_time_shutdown
entry 69b328, xm1_time_start
entry 69b7a4, xm1_time_cancel
entry 69b9c4, xm1_time_delay
entry 69bdc0, xm1_time_ticks
entry 69c364, xm1_time_create_delay
entry 69c3f8, xm1_time_delete_delay
entry 69c430, xm1_time_arm_delay
entry 69c4a4, xm1_time_disarm_delay
entry 69c628, xm1_time_ticks
