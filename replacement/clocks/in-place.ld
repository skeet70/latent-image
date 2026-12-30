/* The clock levels, gates and AV clock over stock's bodies in `[0x649624, 0x64a614)`, each entry's body at its stock address,
   and their state in stock's `[0x9c1e30, 0x9c2644)`, uncached. */
ENTRY(xm1_clocks_start)

xm1_clocks_keep_gates_open = 0x4089e810;
xm1_clocks_enter_critical = 0x7235d8;
xm1_clocks_leave_critical = 0x7236b0;
xm1_clocks_allocate_handle = 0x65722c;

MEMORY
{
  START (rx) : ORIGIN = 0x649624, LENGTH = 0x64982c - 0x649624
  REQUEST_PERFORMANCE (rx) : ORIGIN = 0x64982c, LENGTH = 0x649988 - 0x64982c
  PERFORMANCE_LIMIT (rx) : ORIGIN = 0x649988, LENGTH = 0x6499d0 - 0x649988
  REQUEST_LEVEL (rx) : ORIGIN = 0x6499d0, LENGTH = 0x649ab0 - 0x6499d0
  SET_AV_CLOCK (rx) : ORIGIN = 0x649ab0, LENGTH = 0x649c4c - 0x649ab0
  OPEN_GATE (rx) : ORIGIN = 0x649c4c, LENGTH = 0x649ddc - 0x649c4c
  CLOSE_GATE (rx) : ORIGIN = 0x649ddc, LENGTH = 0x64a010 - 0x649ddc
  SET_LIMIT (rx) : ORIGIN = 0x64a010, LENGTH = 0x64a614 - 0x64a010
  STATE (rw) : ORIGIN = 0x409c1e30, LENGTH = 0x9c2644 - 0x9c1e30
}

SECTIONS
{
  .start : { KEEP(*(.text.xm1_clocks_start)) } > START
  .request_performance : { KEEP(*(.text.xm1_clocks_request_performance)) } > REQUEST_PERFORMANCE
  .performance_limit : { KEEP(*(.text.xm1_clocks_performance_limit)) } > PERFORMANCE_LIMIT
  .request_level : { KEEP(*(.text.xm1_clocks_request_level)) } > REQUEST_LEVEL
  .set_av_clock : { KEEP(*(.text.xm1_clocks_set_av_clock)) } > SET_AV_CLOCK
  .open_gate : { KEEP(*(.text.xm1_clocks_open_gate)) *(.text.*await_av_clock*) } > OPEN_GATE
  .close_gate : { KEEP(*(.text.xm1_clocks_close_gate)) } > CLOSE_GATE
  .set_limit : { KEEP(*(.text.xm1_clocks_set_limit)) } > SET_LIMIT
  .shared : { *(.text .text.* .rodata .rodata.*) } > SET_LIMIT
  .state (NOLOAD) : { *(.data.*STATE* .bss.*STATE*) } > STATE
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > SET_LIMIT
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(xm1_clocks_start == 0x649624, "start moved")
ASSERT(xm1_clocks_request_performance == 0x64982c, "request_performance moved")
ASSERT(xm1_clocks_performance_limit == 0x649988, "performance_limit moved")
ASSERT(xm1_clocks_request_level == 0x6499d0, "request_level moved")
ASSERT(xm1_clocks_set_av_clock == 0x649ab0, "set_av_clock moved")
ASSERT(xm1_clocks_open_gate == 0x649c4c, "open_gate moved")
ASSERT(xm1_clocks_close_gate == 0x649ddc, "close_gate moved")
ASSERT(xm1_clocks_set_limit == 0x64a010, "set_limit moved")
ASSERT(SIZEOF(.forbidden) == 0, "initialized or unplaced writable data")
