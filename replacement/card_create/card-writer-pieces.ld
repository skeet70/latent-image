SECTIONS {
  /* Pieces of Root's old code. */
  .question 0xf07de8 : { KEEP(*(.text.xm1_card_name_free)) *(.text.picture_*) *(.text.create_*) *(.text.xm1_create_*) *(.text.xm1_picture_*) KEEP(*(.data.guard)) KEEP(*(.data.guard_created)) }
  .state 0xf257a0 : { KEEP(*(.state.stop)) KEEP(*(.state.lost)) KEEP(*(.state.*)) }
  .catalog 0xf335b0 : { *(.text.*filesystem_writer*4Work5close*) *(.text.*filesystem_writer*check_dots*) *(.text.*filesystem_writer*fat_place*) *(.text.*18filesystem_catalog*) *(.text.*16filesystem_mount*) *(.text.*picture_stock7mounted*) *(.text.*17filesystem_tables*) *(.text.*17filesystem_permit*) }
  .writer 0xf69c60 : { *(.text.*17filesystem_writer*) *(.text._RNvNtCs*13picture_stock11make_folder) *(.text._RNvNtCs*13picture_stock4lost) }
  .body 0xf9ed44 : { *(.text*) *(.rodata*) }
  .data : { *(.data*) *(.got*) }
  .bss : { *(.bss*) *(COMMON) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.eh_frame*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}
ASSERT(ADDR(.question) + SIZEOF(.question) <= 0xf08c00, "the entries leave the create's piece")
ASSERT(ADDR(.state) + SIZEOF(.state) <= 0xf28e38, "the state leaves its piece")
ASSERT(ADDR(.catalog) + SIZEOF(.catalog) <= 0xf37854, "the catalog leaves its piece")
ASSERT(ADDR(.writer) + SIZEOF(.writer) <= 0xf6c8fc, "the writer leaves its piece")
ASSERT(ADDR(.body) + SIZEOF(.body) <= 0xfa2e58, "the code leaves its piece")
ASSERT(SIZEOF(.data) == 0 && SIZEOF(.bss) == 0, "the unit has other writable statics")
