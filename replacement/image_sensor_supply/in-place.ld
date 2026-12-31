/* The sensor's supply over stock's steps, switches and lists in `[0x1002dbc, 0x10032cc)`: three entries at their stock
   addresses, the lists before them and the state behind them, which the image loads. The code is in the room of `0x67c648`,
   which nothing in stock calls or names. */
ENTRY(xm1_image_sensor_supply_switch)

xm1_image_sensor_supply_enter_critical = 0x7235d8;
xm1_image_sensor_supply_leave_critical = 0x7236b0;
xm1_image_sensor_supply_start_clock = 0xef3130;
xm1_image_sensor_supply_stop_clock = 0xef325c;
xm1_image_sensor_supply_run_list = 0x743cb0;

MEMORY
{
  LISTS (r) : ORIGIN = 0x1002dbc, LENGTH = 0x1003020 - 0x1002dbc
  IS_ON (rx) : ORIGIN = 0x1003020, LENGTH = 0x1003040 - 0x1003020
  SWITCH (rx) : ORIGIN = 0x1003040, LENGTH = 0x100312c - 0x1003040
  SWITCH_IN_RESET (rx) : ORIGIN = 0x100312c, LENGTH = 0x100317c - 0x100312c
  STATE (rwx) : ORIGIN = 0x100317c, LENGTH = 0x10032cc - 0x100317c
  CODE (rx) : ORIGIN = 0x67c648, LENGTH = 0x67cd7c - 0x67c648
}

SECTIONS
{
  .panics : { *(.text.*panicking*) } > CODE
  .is_on : { KEEP(*(.text.xm1_image_sensor_supply_is_on)) } > IS_ON
  .switch : { KEEP(*(.text.xm1_image_sensor_supply_switch)) } > SWITCH
  .switch_in_reset : { KEEP(*(.text.xm1_image_sensor_supply_switch_in_reset)) } > SWITCH_IN_RESET
  .lists : { *(.rodata .rodata.*) } > LISTS
  .state : { *(.data.state) } > STATE
  .code : { *(.text .text.*) } > CODE
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > STATE
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(xm1_image_sensor_supply_is_on == 0x1003020, "is_on moved")
ASSERT(xm1_image_sensor_supply_switch == 0x1003040, "switch moved")
ASSERT(xm1_image_sensor_supply_switch_in_reset == 0x100312c, "switch_in_reset moved")
ASSERT(SIZEOF(.panics) == 0, "a panic path")
ASSERT(SIZEOF(.forbidden) == 0, "other writable data")
