/* Message 0x3c0c and its start-up in stock's detector, `[0xf7e624, 0xf7fb04)`. */
ENTRY(xm1_flicker_message)

xm1_stock_scaled = 0xef5690;
xm1_stock_clean = 0x740e3c;
xm1_stock_trace = 0x72872c;
xm1_stock_scene_offset = 0xfb1c6c;
xm1_stock_divide = 0x4d978;
memset = 0x742154;
memcpy = 0x89d908;
__aeabi_memcpy = 0x89d908;
__aeabi_memcpy4 = 0x89d908;
__aeabi_memcpy8 = 0x89d908;
__aeabi_memmove8 = 0x89d908;
__aeabi_uidiv = 0x4d978;
__aeabi_uldivmod = 0x89bed0;

MEMORY
{
  FRONT (rx) : ORIGIN = 0xf7e624, LENGTH = 0xf7f104 - 0xf7e624
  ENTRIES (rx) : ORIGIN = 0xf7f104, LENGTH = 0xf7f118 - 0xf7f104
  BACK (rx) : ORIGIN = 0xf7f118, LENGTH = 0xf7fb04 - 0xf7f118
}

SECTIONS
{
  .front : { KEEP(*(.text.xm1_flicker_message)) } > FRONT
  .start_entry 0xf7f104 : { LONG(0xea000000 | (((xm1_flicker_start - 0xf7f104 - 8) >> 2) & 0xffffff)) } > ENTRIES
  .message_entry 0xf7f114 : { LONG(0xea000000 | (((xm1_flicker_message - 0xf7f114 - 8) >> 2) & 0xffffff)) } > ENTRIES
  .back : { KEEP(*(.text.xm1_flicker_start)) *(.text .text.*) *(.rodata .rodata.*) } > BACK
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > BACK
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(SIZEOF(.forbidden) == 0, "writable data")
