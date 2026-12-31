/* The stock entries retained code calls, timer callbacks and interrupt handlers, one branch each. */
.syntax unified
.arch armv7-r
.arm

.macro entry address, target
  .section .entry.\address, "ax", %progbits
  .global xm1_input_entry_\address
  .type xm1_input_entry_\address, %function
xm1_input_entry_\address:
  b \target
  .size xm1_input_entry_\address, . - xm1_input_entry_\address
.endm

/* Stock's table at 0x82810c lists the handlers from slot 0, at the highest address, to slot 4. */
.macro handler address, slot
  .section .entry.\address, "ax", %progbits
  .global xm1_input_entry_\address
  .type xm1_input_entry_\address, %function
xm1_input_entry_\address:
  mov r0, #\slot
  b xm1_input_shutter
  .size xm1_input_entry_\address, . - xm1_input_entry_\address
.endm

entry 6a0bb0, xm1_input_supply_state
entry 6a0cc4, xm1_input_set_settled
entry 6a0d00, xm1_input_is_settled
entry 6a0d40, xm1_input_set_repeat
entry 6a1ad0, xm1_input_set_voltage_profile
entry 6a1c50, xm1_input_deliver
entry 6a1e5c, xm1_input_early_start
entry 6a27a8, xm1_input_release_all
entry 6a282c, xm1_input_start
entry 6a2d00, xm1_input_set_combination
handler 6a2f44, 4
handler 6a2f58, 3
handler 6a2f6c, 2
handler 6a2f80, 1
handler 6a2f94, 0
entry 6a33f0, xm1_input_scan
entry 6a3b4c, xm1_input_scan_dials
entry 6a406c, xm1_input_start_dials
