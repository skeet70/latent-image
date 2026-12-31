/* Message 0x3d01 in stock's body, `[0xf7aa88, 0xf7e364)`, which both cores' dispatch stubs call. */
ENTRY(xm1_evaluation_message)

xm1_stock_clean = 0x740e3c;
xm1_stock_invalidate = 0x740e74;
xm1_stock_divide_signed = 0x89aa90;
xm1_stock_limits = 0xf7809c;
xm1_stock_contrast = 0xf557f0;
xm1_stock_colour = 0xf55aec;
xm1_stock_area = 0xf55e98;
xm1_stock_extra = 0xf54f0c;
xm1_stock_corrected = 0xf73c1c;
xm1_stock_with_selection = 0xf73ec8;
xm1_stock_film_pair = 0xef7570;
xm1_stock_highlights = 0xf549d8;
xm1_stock_highlight_correction = 0xf5f734;
xm1_stock_selection_correction = 0xf5f86c;
xm1_stock_brightest = 0xf54c2c;
xm1_stock_profile_prepare = 0xf620a8;
xm1_stock_candidates = 0xf73fc0;
xm1_stock_choose = 0xf740e8;
xm1_stock_entry = 0xf74268;
xm1_stock_own_entry = 0xf7a9ec;
xm1_stock_evaluated = 0xf73984;
xm1_stock_difference = 0xf73af4;
xm1_stock_announce = 0xf738b8;
xm1_stock_exposure_level = 0x746bf8;
xm1_stock_entry_decade = 0xef74d0;
xm1_stock_time_index = 0x746834;
xm1_stock_time = 0x746804;
xm1_stock_longest = 0xf77f84;
xm1_stock_spread = 0xf78e30;
xm1_stock_step_pressed = 0xf792e4;
xm1_stock_step_direct = 0xf79934;
xm1_stock_reach = 0xf78f58;
xm1_stock_settle_longer = 0xf79000;
xm1_stock_settle_shorter = 0xf790a0;
xm1_stock_step = 0xf7a3ec;
xm1_stock_unadjusted = 0xf7a4c8;
xm1_stock_found = 0xf80794;
xm1_stock_compensation_level = 0xf5f57c;
xm1_stock_gain_word = 0xef743c;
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
