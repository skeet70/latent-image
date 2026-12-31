/* The opening of image 6's areas in stock's `[0x73b760, 0x73c0d4)`, and the load command's entry at `0x6a9844`. */
ENTRY(xm1_areas_start)

/* Stock reads the table through the address without a cache. */
xm1_stock_areas = 0x4061c1b0;
xm1_stock_waiting = 0x914838;
xm1_stock_take = 0x724b68;
xm1_stock_give = 0x724c00;
xm1_stock_delay = 0x69b9c4;
xm1_stock_mask = 0x7235d8;
xm1_stock_unmask = 0x7236b0;

MEMORY
{
  LOAD (rx) : ORIGIN = 0x6a9844, LENGTH = 0x6a9854 - 0x6a9844
  ENTRIES (rx) : ORIGIN = 0x73b7a0, LENGTH = 0x73b928 - 0x73b7a0
  CODE (rx) : ORIGIN = 0x73b928, LENGTH = 0x73bf64 - 0x73b928
  START (rx) : ORIGIN = 0x73bf64, LENGTH = 0x73c0d4 - 0x73bf64
}

SECTIONS
{
  .load : { LONG(0xea000000 | (((xm1_areas_load - 0x6a9844 - 8) >> 2) & 0xffffff)) } > LOAD
  .entry_73b7a0 0x73b7a0 : { *(.text.xm1_area_ready) } > ENTRIES
  .entry_73b834 0x73b834 : { *(.text.xm1_area_when_open) } > ENTRIES
  .entry_73b924 0x73b924 : { LONG(0xe7f0def0) } > ENTRIES
  .start : { *(.text.xm1_areas_start) } > START
  .text : { *(.text .text.*) *(.rodata .rodata.*) } > CODE
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > CODE
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(SIZEOF(.forbidden) == 0, "writable data")
ASSERT(xm1_area_ready == 0x73b7a0 && xm1_area_when_open == 0x73b834 && xm1_areas_start == 0x73bf64, "an entry has moved")
