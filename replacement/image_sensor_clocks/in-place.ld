/* The sensor's clocks over stock's bodies in `[0xef3130, 0xef3340)` and its two tables of levels behind them, each entry at its
   stock address. The gate's handle stays in stock's word at `0x169c1cc`, which the image loads as 0. */
ENTRY(xm1_image_sensor_clocks_start)

xm1_image_sensor_clocks_enter_critical = 0x7235d8;
xm1_image_sensor_clocks_leave_critical = 0x7236b0;
xm1_image_sensor_clocks_configuration = 0x69f8fc;
xm1_image_sensor_clocks_set_av_clock = 0x649ab0;
xm1_image_sensor_clocks_request_level = 0x6499d0;
xm1_image_sensor_clocks_open_gate = 0x649c4c;
xm1_image_sensor_clocks_close_gate = 0x649ddc;

MEMORY
{
  START (rx) : ORIGIN = 0xef3130, LENGTH = 0xef320c - 0xef3130
  REQUEST_CLOCK_9 (rx) : ORIGIN = 0xef320c, LENGTH = 0xef3234 - 0xef320c
  REQUEST_CLOCK_2 (rx) : ORIGIN = 0xef3234, LENGTH = 0xef325c - 0xef3234
  STOP (rx) : ORIGIN = 0xef325c, LENGTH = 0xef3340 - 0xef325c
  TABLES (rx) : ORIGIN = 0xef3340, LENGTH = 0xef3350 - 0xef3340
  STATE (rw) : ORIGIN = 0x169c1cc, LENGTH = 4
}

SECTIONS
{
  .panics : { *(.text.*panicking*) } > STOP
  .start : { KEEP(*(.text.xm1_image_sensor_clocks_start)) } > START
  .request_clock_9 : { KEEP(*(.text.xm1_image_sensor_clocks_request_clock_9)) } > REQUEST_CLOCK_9
  .request_clock_2 : { KEEP(*(.text.xm1_image_sensor_clocks_request_clock_2)) } > REQUEST_CLOCK_2
  .stop : { KEEP(*(.text.xm1_image_sensor_clocks_stop)) } > STOP
  .switch : { *(.text.*6switch*) } > START
  .tables : { *(.rodata .rodata.*) } > TABLES
  .shared : { *(.text .text.*) } > STOP
  .state (NOLOAD) : { *(.bss .bss.*) } > STATE
  .forbidden : { *(.data .data.* COMMON) } > STOP
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(xm1_image_sensor_clocks_start == 0xef3130, "start moved")
ASSERT(xm1_image_sensor_clocks_request_clock_9 == 0xef320c, "request_clock_9 moved")
ASSERT(xm1_image_sensor_clocks_request_clock_2 == 0xef3234, "request_clock_2 moved")
ASSERT(xm1_image_sensor_clocks_stop == 0xef325c, "stop moved")
ASSERT(SIZEOF(.panics) == 0, "a panic path")
ASSERT(SIZEOF(.forbidden) == 0, "writable data")
