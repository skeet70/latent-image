/* The start-up phases and the kernel install in the stock extents they replace, with core 1's tasks in the space
   `wrappers.ld` leaves free. */
ENTRY(xm1_start_phase)

xm1_stock_preloaded = 0x657184;
xm1_stock_fill = 0x7221a0;
xm1_stock_create = 0x725dd8;
xm1_stock_clean = 0x42634;
xm1_stock_root = 0x69d160;
xm1_stock_idle = 0x69cbf0;
xm1_stock_standby = 0x69cd58;
xm1_stock_exception_report = 0x69cc6c;
__aeabi_uidiv = 0x4d978;

MEMORY
{
  CORE1 (rx) : ORIGIN = 0x657300, LENGTH = 0x657384 - 0x657300
  START (rx) : ORIGIN = 0x69cdf8, LENGTH = 0x69cf80 - 0x69cdf8
  CLEAR (r) : ORIGIN = 0x69cf80, LENGTH = 4
  INSTALL (rx) : ORIGIN = 0x725a04, LENGTH = 0x725b54 - 0x725a04
}

SECTIONS
{
  .core1 : { *(.text.*5stock11core1_tasks) } > CORE1
  .start : { KEEP(*(.text.xm1_start_phase)) *(.text.*5stock6create) *(.rodata .rodata.*) } > START
  /* The bank's base, `Replacement.FixedImage.Layout`'s `imageBase`. */
  .clear : { xm1_start_clear_end = .; LONG(0xaca400) } > CLEAR
  .install : { *(.text.*5stock7install) *(.text.*5stock4stop) } > INSTALL
  .rest : { *(.text .text.*) } > INSTALL
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > INSTALL
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(SIZEOF(.forbidden) == 0, "writable data")
ASSERT(xm1_start_phase == 0x69cdf8, "the entry moved")
