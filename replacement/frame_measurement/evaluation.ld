/* Message 0x3d01 in stock's body, `[0xf7aa88, 0xf7e364)`, which both cores' dispatch stubs call. */
ENTRY(xm1_evaluation_message)

xm1_stock_clean = 0x740e3c;
xm1_stock_invalidate = 0x740e74;
xm1_stock_divide_signed = 0x89aa90;
xm1_stock_limits = 0xf7809c;
xm1_stock_film_level = 0x772f28;
memset = 0x742154;
memcpy = 0x89d908;
memmove = 0x89d908;
__aeabi_memcpy = 0x89d908;
__aeabi_memcpy4 = 0x89d908;
__aeabi_memcpy8 = 0x89d908;
__aeabi_memmove8 = 0x89d908;
__aeabi_memmove4 = 0x89d908;
__aeabi_memmove = 0x89d908;
__aeabi_uidiv = 0x4d978;
__aeabi_uldivmod = 0x89bed0;

MEMORY
{
  BODY (rx) : ORIGIN = 0xf7aa88, LENGTH = 0xf7e364 - 0xf7aa88
}

SECTIONS
{
  .body : { KEEP(*(.text.xm1_evaluation_message)) *(.text .text.*) *(.rodata .rodata.*) } > BODY
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > BODY
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(xm1_evaluation_message == 0xf7aa88, "the entry moved")
ASSERT(SIZEOF(.forbidden) == 0, "writable data")
