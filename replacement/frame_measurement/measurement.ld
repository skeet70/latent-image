/* Message 0x3d00 in stock's body, `[0xf7448c, 0xf76414)`, which both cores' dispatch stubs call. */
ENTRY(xm1_measurement_message)

xm1_stock_scaled = 0xef5690;
xm1_stock_clean = 0x740e3c;
xm1_stock_invalidate = 0x740e74;
xm1_stock_divide = 0x4d978;
xm1_stock_cell_size = 0xef5658;
xm1_stock_references = 0xf5eba0;
xm1_stock_feature_gains = 0xef643c;
xm1_stock_white_balance = 0xef3434;
xm1_stock_divisor = 0xf53c60;
xm1_stock_level = 0xee98a0;
xm1_stock_level_above = 0xee9998;
xm1_stock_linear = 0xee9ab0;
xm1_stock_mean = 0xf53850;
xm1_stock_scene_weights = 0xf6fa5c;
xm1_stock_areas = 0xf539ac;
xm1_stock_masked = 0xf53a50;
xm1_stock_window_wide = 0xf61e00;
xm1_stock_window_narrow = 0xf61fa0;
xm1_stock_film_level = 0x772f28;
xm1_stock_brightness = 0xfa6cb0;
xm1_stock_selected_levels = 0xf53d90;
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
  BODY (rx) : ORIGIN = 0xf7448c, LENGTH = 0xf76414 - 0xf7448c
}

SECTIONS
{
  .body : { KEEP(*(.text.xm1_measurement_message)) *(.text .text.*) *(.rodata .rodata.*) } > BODY
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > BODY
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(xm1_measurement_message == 0xf7448c, "the entry moved")
ASSERT(SIZEOF(.forbidden) == 0, "writable data")
