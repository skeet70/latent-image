/* Message 0x3c0f in stock's handler and in its calculation, `[0xfe7300, 0xfe765c)`. */
ENTRY(xm1_white_balance_message)

xm1_stock_white_balance = 0xef3434;
xm1_stock_setting = 0x69f8fc;
xm1_stock_setting_word = 0x69fec8;
xm1_stock_trace = 0x72872c;
memset = 0x742154;
memcpy = 0x89d908;
__aeabi_memcpy = 0x89d908;
__aeabi_memcpy4 = 0x89d908;
__aeabi_memcpy8 = 0x89d908;
__aeabi_uidiv = 0x4d978;
__aeabi_idiv = 0x89aa90;
__aeabi_uldivmod = 0x89bed0;

MEMORY
{
  HANDLER (rx) : ORIGIN = 0xf49728, LENGTH = 0xf4977c - 0xf49728
  CODE (rx) : ORIGIN = 0xfe7300, LENGTH = 0xfe765c - 0xfe7300
}

SECTIONS
{
  .handler : { LONG(0xea000000 | (((xm1_white_balance_message - 0xf49728 - 8) >> 2) & 0xffffff)) } > HANDLER
  .text : { KEEP(*(.text.xm1_white_balance_message)) *(.text .text.*) *(.rodata .rodata.*) } > CODE
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > CODE
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(SIZEOF(.forbidden) == 0, "writable data")
