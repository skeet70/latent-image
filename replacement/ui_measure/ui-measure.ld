ENTRY(xm1_ui_measure_start)

xm1_stock_create_task = 0x725dd8;
xm1_stock_sleep = 0x728c60;
xm1_stock_delete_task = 0x72612c;
xm1_stock_after_tasks = 0xf4c368;

MEMORY {
  /* From the end of the Root image's state to the results. The Root image's record follows them at 0xbf19bc. */
  BANK (rwx) : ORIGIN = 0xbefd38, LENGTH = 0xbf1970 - 0xbefd38
  RESULTS (rw) : ORIGIN = 0xbf1970, LENGTH = 0x40
}

SECTIONS
{
  .text : { *(.text*) *(.rodata*) . = ALIGN(4); } > BANK
  .data : { *(.data*) } > BANK
  .state (NOLOAD) : ALIGN(64) {
    KEEP(*(.bss.strip))
    *(.bss.xm1_ui_measure_stack) *(COMMON) . = ALIGN(4);
  } > BANK
  .results (NOLOAD) : { KEEP(*(.bss.results)) } > RESULTS
  ASSERT(SIZEOF(.data) == 0, "the unit has initialised state")
  ASSERT(xm1_ui_measure_strip % 64 == 0, "the strip shares a cache line")
  ASSERT(SIZEOF(.results) == 0x40, "the USB window does not match the results")
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}
