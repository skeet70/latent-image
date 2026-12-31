/* The block at `0xfff42000` over stock's bodies in `[0xda5edc, 0xda61d8)`: each entry at its stock address, and the
   telemetry, which the image loads, behind `configure`. The rest is in the room of stock's setters `[0x681478, 0x683824)`,
   which only these bodies call. */
ENTRY(xm1_window_converter_submit)

xm1_window_converter_enter_critical = 0x7235d8;
xm1_window_converter_leave_critical = 0x7236b0;
xm1_window_converter_take = 0x724b68;
xm1_window_converter_give_back = 0x724c00;
xm1_window_converter_request_level = 0x6499d0;
xm1_window_converter_open_gate = 0x649c4c;
xm1_window_converter_close_gate = 0x649ddc;
xm1_window_converter_attach = 0x64e918;
xm1_window_converter_detach = 0x64eb20;
xm1_window_converter_write_back_cache = 0x42634;
xm1_window_converter_state = 0x14ce454;
xm1_window_converter_gate = 0x89f740;

MEMORY
{
  COMPLETE (rx) : ORIGIN = 0xda5edc, LENGTH = 0xda5f14 - 0xda5edc
  SUM (rx) : ORIGIN = 0xda5f14, LENGTH = 0xda5f24 - 0xda5f14
  FILTER (rx) : ORIGIN = 0xda5f24, LENGTH = 0xda5f34 - 0xda5f24
  PREPARE (rx) : ORIGIN = 0xda5f34, LENGTH = 0xda5f4c - 0xda5f34
  RELEASE (rx) : ORIGIN = 0xda5f4c, LENGTH = 0xda5f5c - 0xda5f4c
  BEGIN (rx) : ORIGIN = 0xda5f5c, LENGTH = 0xda5f88 - 0xda5f5c
  CONFIGURE (rx) : ORIGIN = 0xda5f88, LENGTH = 0xda6070 - 0xda5f88
  SUBMIT (rx) : ORIGIN = 0xda608c, LENGTH = 0xda6158 - 0xda608c
  INITIALIZE (rx) : ORIGIN = 0xda6158, LENGTH = 0xda6184 - 0xda6158
  FINISH (rx) : ORIGIN = 0xda6184, LENGTH = 0xda61d8 - 0xda6184
  TELEMETRY (rwx) : ORIGIN = 0xda6070, LENGTH = 0xda608c - 0xda6070
  CODE (rx) : ORIGIN = 0x681478, LENGTH = 0x683824 - 0x681478
}

SECTIONS
{
  .panics : { *(.text.*panicking*) } > CODE
  .complete : { KEEP(*(.text.xm1_window_converter_complete)) } > COMPLETE
  .sum : { KEEP(*(.text.xm1_window_converter_sum)) } > SUM
  .filter : { KEEP(*(.text.xm1_window_converter_filter)) } > FILTER
  .prepare : { KEEP(*(.text.xm1_window_converter_prepare)) } > PREPARE
  .release : { KEEP(*(.text.xm1_window_converter_release)) } > RELEASE
  .begin : { KEEP(*(.text.xm1_window_converter_begin)) } > BEGIN
  .configure : { KEEP(*(.text.xm1_window_converter_configure)) } > CONFIGURE
  .submit : { KEEP(*(.text.xm1_window_converter_submit)) } > SUBMIT
  .initialize : { KEEP(*(.text.xm1_window_converter_initialize)) } > INITIALIZE
  .finish : { KEEP(*(.text.xm1_window_converter_finish)) } > FINISH
  .telemetry : { *(.data.telemetry) } > TELEMETRY
  .code : { *(.text .text.* .rodata .rodata.*) } > CODE
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > TELEMETRY
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(xm1_window_converter_complete == 0xda5edc, "complete moved")
ASSERT(xm1_window_converter_sum == 0xda5f14, "sum moved")
ASSERT(xm1_window_converter_filter == 0xda5f24, "filter moved")
ASSERT(xm1_window_converter_prepare == 0xda5f34, "prepare moved")
ASSERT(xm1_window_converter_release == 0xda5f4c, "release moved")
ASSERT(xm1_window_converter_begin == 0xda5f5c, "begin moved")
ASSERT(xm1_window_converter_configure == 0xda5f88, "configure moved")
ASSERT(xm1_window_converter_submit == 0xda608c, "submit moved")
ASSERT(xm1_window_converter_initialize == 0xda6158, "initialize moved")
ASSERT(xm1_window_converter_finish == 0xda6184, "finish moved")
ASSERT(SIZEOF(.panics) == 0, "a panic path")
ASSERT(SIZEOF(.forbidden) == 0, "other writable data")
