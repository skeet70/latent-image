/* Message 0x3c10 in stock's handler and in what stock alone calls for it, for live view's 0x3d02 and for 0xfe170c, whose entries
   stay. The code goes where it fits (`--enable-non-contiguous-regions`). */
ENTRY(xm1_shot_balance_message)

xm1_stock_white_balance = 0xef3434;
xm1_stock_custom_white_balance = 0xef4fc8;
xm1_stock_forced_class = 0xef4fd8;
xm1_stock_setting = 0x69f8fc;
xm1_stock_settings_from = 0x6a0010;
xm1_stock_amount = 0xee9ab0;
xm1_stock_mean_level = 0xee9a44;
xm1_stock_short_mean_level = 0xee9a78;
xm1_stock_level = 0xee99f0;
xm1_stock_reference = 0xee98a0;
xm1_stock_profile_level = 0x772f28;
xm1_stock_rate_class = 0x772ff8;
xm1_stock_exposure_level = 0x746c2c;
xm1_stock_sensitivity_level = 0x746bf8;
xm1_stock_pixels_level = 0xef5310;
xm1_stock_age = 0x743dd8;
xm1_stock_trace = 0x72872c;
memset = 0x742154;
memcpy = 0x89d908;
__aeabi_memcpy = 0x89d908;
__aeabi_memcpy4 = 0x89d908;
__aeabi_memcpy8 = 0x89d908;
memmove = 0x89d908;
__aeabi_memmove = 0x89d908;
__aeabi_memmove4 = 0x89d908;
__aeabi_memmove8 = 0x89d908;
__aeabi_uidiv = 0x4d978;
__aeabi_idiv = 0x89aa90;
__aeabi_ldivmod = 0x89be8c;
__aeabi_uldivmod = 0x89bed0;

MEMORY
{
  HANDLER (rx) : ORIGIN = 0xf496d4, LENGTH = 0xf49728 - 0xf496d4
  BLEND_CLASS (rx) : ORIGIN = 0xfe0020, LENGTH = 4
  MARKS (rx) : ORIGIN = 0xfe07ec, LENGTH = 4
  QUESTION (rx) : ORIGIN = 0xfe085c, LENGTH = 4
  CLASS (rx) : ORIGIN = 0xfe0ccc, LENGTH = 4
  CLEAR (rx) : ORIGIN = 0xfe4304, LENGTH = 4
  MEASURE (rx) : ORIGIN = 0xfe4340, LENGTH = 4
  CLASSIFY (rx) : ORIGIN = 0xfe4988, LENGTH = 4
  PLACES (rx) : ORIGIN = 0xfe4bd4, LENGTH = 4
  MOVE (rx) : ORIGIN = 0xfe4ea4, LENGTH = 4
  FIRST (rx) : ORIGIN = 0xfe52c0, LENGTH = 4
  DISTANCES (rx) : ORIGIN = 0xfe53d0, LENGTH = 4
  SECOND (rx) : ORIGIN = 0xfe54cc, LENGTH = 4
  REDUCE (rx) : ORIGIN = 0xfe5648, LENGTH = 4
  FINISH (rx) : ORIGIN = 0xfe5c20, LENGTH = 4
  DRAW (rx) : ORIGIN = 0xfe65b0, LENGTH = 4
  CODE0 (rx) : ORIGIN = 0xfe1a1c, LENGTH = 0xfe3cbc - 0xfe1a1c
  CODE1 (rx) : ORIGIN = 0xfde670, LENGTH = 0xfe0020 - 0xfde670
  CODE2 (rx) : ORIGIN = 0xfe0cd0, LENGTH = 0xfe170c - 0xfe0cd0
  CODE3 (rx) : ORIGIN = 0xfe5c24, LENGTH = 0xfe65b0 - 0xfe5c24
  CODE4 (rx) : ORIGIN = 0xfe4344, LENGTH = 0xfe4988 - 0xfe4344
  CODE5 (rx) : ORIGIN = 0xfe564c, LENGTH = 0xfe5c20 - 0xfe564c
  CODE6 (rx) : ORIGIN = 0xfe0860, LENGTH = 0xfe0ccc - 0xfe0860
  CODE7 (rx) : ORIGIN = 0xfe0024, LENGTH = 0xfe044c - 0xfe0024
  CODE8 (rx) : ORIGIN = 0xfe4ea8, LENGTH = 0xfe52c0 - 0xfe4ea8
  CODE9 (rx) : ORIGIN = 0xfde2dc, LENGTH = 0xfde63c - 0xfde2dc
  CODE10 (rx) : ORIGIN = 0xfe4bd8, LENGTH = 0xfe4ea4 - 0xfe4bd8
  CODE11 (rx) : ORIGIN = 0xfe498c, LENGTH = 0xfe4bd4 - 0xfe498c
}

SECTIONS
{
  .handler : { LONG(0xea000000 | (((xm1_shot_balance_message - 0xf496d4 - 8) >> 2) & 0xffffff)) } > HANDLER
  .blend_class : { LONG(0xea000000 | (((xm1_balance_blend_class - 0xfe0020 - 8) >> 2) & 0xffffff)) } > BLEND_CLASS
  .marks : { LONG(0xea000000 | (((xm1_balance_marks_ready - 0xfe07ec - 8) >> 2) & 0xffffff)) } > MARKS
  .question : { LONG(0xea000000 | (((xm1_balance_question - 0xfe085c - 8) >> 2) & 0xffffff)) } > QUESTION
  .class : { LONG(0xea000000 | (((xm1_balance_class - 0xfe0ccc - 8) >> 2) & 0xffffff)) } > CLASS
  .clear : { LONG(0xea000000 | (((xm1_balance_clear - 0xfe4304 - 8) >> 2) & 0xffffff)) } > CLEAR
  .measure : { LONG(0xea000000 | (((xm1_balance_measure - 0xfe4340 - 8) >> 2) & 0xffffff)) } > MEASURE
  .classify : { LONG(0xea000000 | (((xm1_balance_classify - 0xfe4988 - 8) >> 2) & 0xffffff)) } > CLASSIFY
  .places : { LONG(0xea000000 | (((xm1_balance_places - 0xfe4bd4 - 8) >> 2) & 0xffffff)) } > PLACES
  .move : { LONG(0xea000000 | (((xm1_balance_move - 0xfe4ea4 - 8) >> 2) & 0xffffff)) } > MOVE
  .first : { LONG(0xea000000 | (((xm1_balance_first - 0xfe52c0 - 8) >> 2) & 0xffffff)) } > FIRST
  .distances : { LONG(0xea000000 | (((xm1_balance_distances - 0xfe53d0 - 8) >> 2) & 0xffffff)) } > DISTANCES
  .second : { LONG(0xea000000 | (((xm1_balance_second - 0xfe54cc - 8) >> 2) & 0xffffff)) } > SECOND
  .reduce : { LONG(0xea000000 | (((xm1_balance_reduce - 0xfe5648 - 8) >> 2) & 0xffffff)) } > REDUCE
  .finish : { LONG(0xea000000 | (((xm1_balance_finish - 0xfe5c20 - 8) >> 2) & 0xffffff)) } > FINISH
  .draw : { LONG(0xea000000 | (((xm1_balance_draw - 0xfe65b0 - 8) >> 2) & 0xffffff)) } > DRAW
  .text0 : { *(.text .text.*) *(.rodata .rodata.*) } > CODE0
  .text1 : { *(.text .text.*) *(.rodata .rodata.*) } > CODE1
  .text2 : { *(.text .text.*) *(.rodata .rodata.*) } > CODE2
  .text3 : { *(.text .text.*) *(.rodata .rodata.*) } > CODE3
  .text4 : { *(.text .text.*) *(.rodata .rodata.*) } > CODE4
  .text5 : { *(.text .text.*) *(.rodata .rodata.*) } > CODE5
  .text6 : { *(.text .text.*) *(.rodata .rodata.*) } > CODE6
  .text7 : { *(.text .text.*) *(.rodata .rodata.*) } > CODE7
  .text8 : { *(.text .text.*) *(.rodata .rodata.*) } > CODE8
  .text9 : { *(.text .text.*) *(.rodata .rodata.*) } > CODE9
  .text10 : { *(.text .text.*) *(.rodata .rodata.*) } > CODE10
  .text11 : { *(.text .text.*) *(.rodata .rodata.*) } > CODE11
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > CODE0
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(SIZEOF(.forbidden) == 0, "writable data")
