/* Message 0x3c11 in stock's handler and in its calculation, `[0xfe765c, 0xfe7f3c)`. */
ENTRY(xm1_exposure_light_message)

xm1_stock_white_balance = 0xef3434;
xm1_stock_setting = 0x69f8fc;
xm1_stock_tone_curve = 0xeee4c0;
xm1_stock_profile_level = 0x772f28;
xm1_stock_sensitivity_class = 0xef743c;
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
  HANDLER (rx) : ORIGIN = 0xf49614, LENGTH = 0xf49668 - 0xf49614
  CODE (rx) : ORIGIN = 0xfe765c, LENGTH = 0xfe7f3c - 0xfe765c
}

SECTIONS
{
  .handler : { LONG(0xea000000 | (((xm1_exposure_light_message - 0xf49614 - 8) >> 2) & 0xffffff)) } > HANDLER
  .text : { KEEP(*(.text.xm1_exposure_light_message)) *(.text .text.*) *(.rodata .rodata.*) } > CODE
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > CODE
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(SIZEOF(.forbidden) == 0, "writable data")
