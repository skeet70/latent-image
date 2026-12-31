/* Message 0x3c0e in stock's handler and in its calculation with the calculation's tables, `[0xfb1ee4, 0xfb236c)`. */
ENTRY(xm1_capture_floor_message)

xm1_stock_scaled = 0xef5690;
xm1_stock_clean = 0x740e3c;
xm1_stock_trace = 0x72872c;
xm1_stock_scene_offset = 0xfb1c6c;
xm1_stock_divide = 0x4d978;
memset = 0x742154;
memcpy = 0x89d908;
__aeabi_memcpy = 0x89d908;
__aeabi_memcpy4 = 0x89d908;
__aeabi_uidiv = 0x4d978;
__aeabi_uldivmod = 0x89bed0;

MEMORY
{
  HANDLER (rx) : ORIGIN = 0xf4977c, LENGTH = 0xf497d0 - 0xf4977c
  CODE (rx) : ORIGIN = 0xfb1ee4, LENGTH = 0xfb236c - 0xfb1ee4
}

SECTIONS
{
  .handler : { LONG(0xea000000 | (((xm1_capture_floor_message - 0xf4977c - 8) >> 2) & 0xffffff)) } > HANDLER
  .text : { KEEP(*(.text.xm1_capture_floor_message)) *(.text .text.*) *(.rodata .rodata.*) } > CODE
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > CODE
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(SIZEOF(.forbidden) == 0, "writable data")
