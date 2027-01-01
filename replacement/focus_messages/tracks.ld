/* Message 0x3c12 in stock's handler and in its calculation. Stock's 0x3c04 calls 0xf8bc10, whose entry stays. */
ENTRY(xm1_tracks_message)

xm1_stock_trace = 0x72872c;
__aeabi_uldivmod = 0x89bed0;

MEMORY
{
  HANDLER (rx) : ORIGIN = 0xf4935c, LENGTH = 0xf49384 - 0xf4935c
  FOLLOW (rx) : ORIGIN = 0xf8bc10, LENGTH = 0xf8bcec - 0xf8bc10
  AREA (rx) : ORIGIN = 0xf8c198, LENGTH = 0xf8c2b0 - 0xf8c198
  CODE (rx) : ORIGIN = 0xf8d620, LENGTH = 0xf8d754 - 0xf8d620
}

SECTIONS
{
  .handler : { LONG(0xea000000 | (((xm1_tracks_message - 0xf4935c - 8) >> 2) & 0xffffff)) } > HANDLER
  .follow : { KEEP(*(.text.xm1_tracks_follow)) } > FOLLOW
  .area : { *(.text.*6tracks11follow_area*) } > AREA
  .text : { KEEP(*(.text.xm1_tracks_message)) *(.text .text.*) *(.rodata .rodata.*) } > CODE
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > CODE
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(SIZEOF(.forbidden) == 0, "writable data")
