ENTRY(xm1_card_survey_scan)
card_reader_volume_read = 0x700cd8;
card_reader_volume_of = 0x7021b0;
card_survey_drive = 0x712d08;
card_survey_stock_scan_rest = 0x719de4;
SECTIONS {
  .scan_branch 0x719de0 : { KEEP(*(.text.card_survey_scan_branch)) }
  /* Two pieces of Root's old code. */
  .body 0xf9ed44 : { *(.text*) *(.rodata*) }
  .state 0xf69c60 : { KEEP(*(.state.*)) }
  .data : { *(.data*) *(.got*) }
  .bss : { *(.bss*) *(COMMON) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.eh_frame*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}
ASSERT(ADDR(.body) + SIZEOF(.body) <= 0xfa2e58, "the code leaves its piece")
ASSERT(ADDR(.state) + SIZEOF(.state) <= 0xf6c8fc, "the state leaves its piece")
ASSERT(SIZEOF(.scan_branch) == 4 && SIZEOF(.data) == 0 && SIZEOF(.bss) == 0, "the unit has other writable statics")
