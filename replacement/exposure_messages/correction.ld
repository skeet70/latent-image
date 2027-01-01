/* Message 0x3c01 in stock's handler, and in what stock alone calls for it and for live view's 0x3d01, whose entries stay. The
   code goes where it fits (`--enable-non-contiguous-regions`), the largest functions first. */
ENTRY(xm1_exposure_correction_message)

xm1_stock_setting = 0x69f8fc;
xm1_stock_settings_from = 0x6a0010;
xm1_stock_amount = 0xee9ab0;
xm1_stock_mean_level = 0xee9a44;
xm1_stock_short_mean_level = 0xee9a78;
xm1_stock_level = 0xee99f0;
xm1_stock_profile_level = 0x772f28;
xm1_stock_shift = 0xf4e8cc;
xm1_stock_limit = 0xf54570;
memset = 0x742154;
memcpy = 0x89d908;
__aeabi_memcpy = 0x89d908;
__aeabi_memcpy4 = 0x89d908;
__aeabi_memcpy8 = 0x89d908;
__aeabi_uidiv = 0x4d978;
__aeabi_idiv = 0x89aa90;
__aeabi_ldivmod = 0x89be8c;
__aeabi_uldivmod = 0x89bed0;

MEMORY
{
  HANDLER (rx) : ORIGIN = 0xf4968c, LENGTH = 0xf496b0 - 0xf4968c
  MEAN (rx) : ORIGIN = 0xf53850, LENGTH = 4
  SCENE (rx) : ORIGIN = 0xf539ac, LENGTH = 4
  MASKED (rx) : ORIGIN = 0xf53a50, LENGTH = 4
  TOGETHER (rx) : ORIGIN = 0xf53d90, LENGTH = 4
  DRAW (rx) : ORIGIN = 0xf54910, LENGTH = 4
  HIGHEST (rx) : ORIGIN = 0xf549d8, LENGTH = 4
  RANGE (rx) : ORIGIN = 0xf54c2c, LENGTH = 4
  NEARLY_FULL (rx) : ORIGIN = 0xf54f0c, LENGTH = 4
  BRIGHT (rx) : ORIGIN = 0xf5553c, LENGTH = 4
  CONTRAST (rx) : ORIGIN = 0xf557f0, LENGTH = 4
  COLOUR (rx) : ORIGIN = 0xf55aec, LENGTH = 4
  AREA (rx) : ORIGIN = 0xf55e98, LENGTH = 4
  PROGRAM (rx) : ORIGIN = 0xf560a0, LENGTH = 4
  BOUND (rx) : ORIGIN = 0xf561e0, LENGTH = 4
  SECOND_BENDS (rx) : ORIGIN = 0xf5ed38, LENGTH = 4
  BENDS (rx) : ORIGIN = 0xf5ee68, LENGTH = 4
  WINDOW (rx) : ORIGIN = 0xf61e00, LENGTH = 4
  WIDE_WINDOW (rx) : ORIGIN = 0xf61fa0, LENGTH = 4
  FINISH (rx) : ORIGIN = 0xf620a8, LENGTH = 4
  CODE0 (rx) : ORIGIN = 0xf635dc, LENGTH = 0xf643a4 - 0xf635dc
  CODE1 (rx) : ORIGIN = 0xf53d94, LENGTH = 0xf54570 - 0xf53d94
  CODE2 (rx) : ORIGIN = 0xf54f10, LENGTH = 0xf5553c - 0xf54f10
  CODE3 (rx) : ORIGIN = 0xf5ee6c, LENGTH = 0xf5f2d8 - 0xf5ee6c
  CODE4 (rx) : ORIGIN = 0xf53424, LENGTH = 0xf53850 - 0xf53424
  CODE5 (rx) : ORIGIN = 0xf620ac, LENGTH = 0xf624a8 - 0xf620ac
  CODE6 (rx) : ORIGIN = 0xf55af0, LENGTH = 0xf55e98 - 0xf55af0
  CODE7 (rx) : ORIGIN = 0xf557f4, LENGTH = 0xf55aec - 0xf557f4
  CODE8 (rx) : ORIGIN = 0xf54c30, LENGTH = 0xf54f0c - 0xf54c30
  CODE9 (rx) : ORIGIN = 0xf55540, LENGTH = 0xf557f0 - 0xf55540
  CODE10 (rx) : ORIGIN = 0xf549dc, LENGTH = 0xf54c2c - 0xf549dc
  CODE11 (rx) : ORIGIN = 0xf53a54, LENGTH = 0xf53c60 - 0xf53a54
  CODE12 (rx) : ORIGIN = 0xf55e9c, LENGTH = 0xf560a0 - 0xf55e9c
  CODE13 (rx) : ORIGIN = 0xf61e04, LENGTH = 0xf61fa0 - 0xf61e04
  CODE14 (rx) : ORIGIN = 0xf560a4, LENGTH = 0xf561e0 - 0xf560a4
  CODE15 (rx) : ORIGIN = 0xf5ed3c, LENGTH = 0xf5ee68 - 0xf5ed3c
  CODE16 (rx) : ORIGIN = 0xf61fa4, LENGTH = 0xf620a8 - 0xf61fa4
  CODE17 (rx) : ORIGIN = 0xf538d4, LENGTH = 0xf539ac - 0xf538d4
  CODE18 (rx) : ORIGIN = 0xf54914, LENGTH = 0xf549d8 - 0xf54914
  CODE19 (rx) : ORIGIN = 0xf539b0, LENGTH = 0xf53a50 - 0xf539b0
  CODE20 (rx) : ORIGIN = 0xf561e4, LENGTH = 0xf56280 - 0xf561e4
  CODE21 (rx) : ORIGIN = 0xf53854, LENGTH = 0xf5387c - 0xf53854
}

SECTIONS
{
  .handler : { LONG(0xea000000 | (((xm1_exposure_correction_message - 0xf4968c - 8) >> 2) & 0xffffff)) } > HANDLER
  .mean : { LONG(0xea000000 | (((xm1_correction_mean - 0xf53850 - 8) >> 2) & 0xffffff)) } > MEAN
  .scene : { LONG(0xea000000 | (((xm1_correction_scene - 0xf539ac - 8) >> 2) & 0xffffff)) } > SCENE
  .masked : { LONG(0xea000000 | (((xm1_correction_masked - 0xf53a50 - 8) >> 2) & 0xffffff)) } > MASKED
  .together : { LONG(0xea000000 | (((xm1_correction_together - 0xf53d90 - 8) >> 2) & 0xffffff)) } > TOGETHER
  .draw : { LONG(0xea000000 | (((xm1_correction_draw - 0xf54910 - 8) >> 2) & 0xffffff)) } > DRAW
  .highest : { LONG(0xea000000 | (((xm1_correction_highest - 0xf549d8 - 8) >> 2) & 0xffffff)) } > HIGHEST
  .range : { LONG(0xea000000 | (((xm1_correction_range - 0xf54c2c - 8) >> 2) & 0xffffff)) } > RANGE
  .nearly_full : { LONG(0xea000000 | (((xm1_correction_nearly_full - 0xf54f0c - 8) >> 2) & 0xffffff)) } > NEARLY_FULL
  .bright : { LONG(0xea000000 | (((xm1_correction_bright - 0xf5553c - 8) >> 2) & 0xffffff)) } > BRIGHT
  .contrast : { LONG(0xea000000 | (((xm1_correction_contrast - 0xf557f0 - 8) >> 2) & 0xffffff)) } > CONTRAST
  .colour : { LONG(0xea000000 | (((xm1_correction_colour - 0xf55aec - 8) >> 2) & 0xffffff)) } > COLOUR
  .area : { LONG(0xea000000 | (((xm1_correction_area - 0xf55e98 - 8) >> 2) & 0xffffff)) } > AREA
  .program : { LONG(0xea000000 | (((xm1_correction_program - 0xf560a0 - 8) >> 2) & 0xffffff)) } > PROGRAM
  .bound : { LONG(0xea000000 | (((xm1_correction_bound - 0xf561e0 - 8) >> 2) & 0xffffff)) } > BOUND
  .second_bends : { LONG(0xea000000 | (((xm1_correction_second_bends - 0xf5ed38 - 8) >> 2) & 0xffffff)) } > SECOND_BENDS
  .bends : { LONG(0xea000000 | (((xm1_correction_bends - 0xf5ee68 - 8) >> 2) & 0xffffff)) } > BENDS
  .window : { LONG(0xea000000 | (((xm1_correction_window - 0xf61e00 - 8) >> 2) & 0xffffff)) } > WINDOW
  .wide_window : { LONG(0xea000000 | (((xm1_correction_wide_window - 0xf61fa0 - 8) >> 2) & 0xffffff)) } > WIDE_WINDOW
  .finish : { LONG(0xea000000 | (((xm1_correction_finish - 0xf620a8 - 8) >> 2) & 0xffffff)) } > FINISH
  .text2 : { *(.text.xm1_exposure_correction_message) *(.text.*xm1_exposure_messages11corrections6masked*) } > CODE2
  .text3 : { *(.text.*xm1_exposure_messages10correctionNtB3_6Answer13correct_scene*) *(.text.*xm1_exposure_messages11corrections10by_program*) } > CODE3
  .text4 : { *(.text.*xm1_exposure_messages11corrections22nearly_full_correction*) } > CODE4
  .text5 : { *(.text.*xm1_exposure_messages5faces4draw*) } > CODE5
  .text6 : { *(.text.*xm1_exposure_messages11corrections6colour*) } > CODE6
  .text7 : { *(.text.*xm1_exposure_messages11corrections8by_count*) *(.text.*6memset) *(.text.*xm1_exposure_messages5faces6follow*) *(.text.*xm1_exposure_messages11correctionsNtB6_7Program12second_bends*) *(.text.*xm1_exposure_messages6levelsNtB3_3Sum2ofAsj4_*) *(.text.*xm1_exposure_messages11corrections9corrected*) } > CODE7
  .text8 : { *(.text.*xm1_exposure_messages11corrections16measure_contrast*) } > CODE8
  .text9 : { *(.text.*xm1_exposure_messages11corrections8contrast*) *(.text.*xm1_exposure_messages5stock6listed*) *(.text.*xm1_exposure_messages11correctionsNtB8_5Bends4read*) } > CODE9
  .text10 : { *(.text.*xm1_exposure_messages7dynamic5range*) *(.text.xm1_correction_together) } > CODE10
  .text12 : { *(.text.*xm1_exposure_messages11corrections6bright*) } > CODE12
  .text13 : { *(.text.*xm1_exposure_messages10correction6window*) } > CODE13
  .text14 : { *(.text.*xm1_exposure_messages11corrections4area*) } > CODE14
  .text15 : { *(.text.*xm1_exposure_messages5faces8together*) } > CODE15
  .text17 : { *(.text.*xm1_exposure_messages10correction8scene_of*) } > CODE17
  .text18 : { *(.text.*xm1_exposure_messages11corrections8brighter*) } > CODE18
  .text19 : { *(.text.xm1_correction_draw) } > CODE19
  .text20 : { *(.text.*xm1_exposure_messages11corrections5bound*) } > CODE20
  .text21 : { } > CODE21
  .text0 : { *(.text .text.*) *(.rodata .rodata.*) } > CODE0
  .text1 : { *(.text.*xm1_exposure_messages10correctionNtB5_6Ending6finish*) *(.text .text.*) *(.rodata .rodata.*) } > CODE1
  .text11 : { *(.text.*xm1_exposure_messages7dynamic10by_highest*) *(.text .text.*) *(.rodata .rodata.*) } > CODE11
  .text16 : { *(.text.*xm1_exposure_messages11correctionsNtB6_7Program5bends*) *(.text .text.*) *(.rodata .rodata.*) } > CODE16
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > CODE0
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(SIZEOF(.forbidden) == 0, "writable data")
