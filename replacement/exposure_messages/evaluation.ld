/* Message 0x3c00 in stock's handler and in its calculation, `[0xf627d0, 0xf635dc)`. */
ENTRY(xm1_exposure_evaluation_message)

xm1_stock_gains = 0xef643c;
xm1_stock_white_balance = 0xef3434;
xm1_stock_cell_size = 0xef5658;
xm1_stock_scaled = 0xef5690;
xm1_stock_divide = 0x4d978;
xm1_stock_level = 0xee99f0;
xm1_stock_long_level = 0xee9998;
memset = 0x742154;
memcpy = 0x89d908;
__aeabi_memcpy = 0x89d908;
__aeabi_memcpy4 = 0x89d908;
__aeabi_memcpy8 = 0x89d908;
__aeabi_uidiv = 0x4d978;
__aeabi_uldivmod = 0x89bed0;

MEMORY
{
  HANDLER (rx) : ORIGIN = 0xf496b0, LENGTH = 0xf496d4 - 0xf496b0
  CODE (rx) : ORIGIN = 0xf627d0, LENGTH = 0xf635dc - 0xf627d0
}

SECTIONS
{
  .handler : { LONG(0xea000000 | (((xm1_exposure_evaluation_message - 0xf496b0 - 8) >> 2) & 0xffffff)) } > HANDLER
  .text : { KEEP(*(.text.xm1_exposure_evaluation_message)) *(.text .text.*) *(.rodata .rodata.*) } > CODE
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > CODE
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(SIZEOF(.forbidden) == 0, "writable data")
