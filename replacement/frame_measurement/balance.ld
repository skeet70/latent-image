/* Message 0x3d02 in stock's body, `[0xfe6cdc, 0xfe7300)`, which both cores' dispatch stubs call. */
ENTRY(xm1_balance_message)

xm1_stock_scaled = 0xef5690;
xm1_stock_slots_prepare = 0xfe085c;
xm1_stock_slots_clear = 0xfe4304;
xm1_stock_slots_fill = 0xfe4340;
xm1_stock_slots_classify = 0xfe4988;
xm1_stock_slots_reclassify = 0xfe4bd4;
xm1_stock_slots_move = 0xfe4ea4;
xm1_stock_slots_weigh = 0xfe65b0;
xm1_stock_envelopes_sum = 0xfe52c0;
xm1_stock_envelopes_limit = 0xfe53d0;
xm1_stock_envelopes_centre = 0xfe54cc;
xm1_stock_slots_blend = 0xfe5648;
xm1_stock_slots_output = 0xfe5c20;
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
  BODY (rx) : ORIGIN = 0xfe6cdc, LENGTH = 0xfe7300 - 0xfe6cdc
}

SECTIONS
{
  .body : { KEEP(*(.text.xm1_balance_message)) *(.text .text.*) *(.rodata .rodata.*) } > BODY
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > BODY
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(xm1_balance_message == 0xfe6cdc, "the entry moved")
ASSERT(SIZEOF(.forbidden) == 0, "writable data")
