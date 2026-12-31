SECTIONS {
  /* Pieces of Root's old code. */
  .question 0xf07de8 : { KEEP(*(.text.xm1_card_name_free)) *(.text.picture_*) *(.text.create_*) *(.text.xm1_create_*) *(.text.xm1_picture_*) KEEP(*(.data.guard)) KEEP(*(.data.guard_created)) }
  .state 0xf257a0 : { KEEP(*(.state.stop)) KEEP(*(.state.lost)) KEEP(*(.state.*)) }
  .stock 0xf2ad5c : { *(.text._RNvNtCs*13picture_stock*) }
  .writer_exfat 0xf30828 : { *(.text.*filesystem_writer*create_folder*) *(.text.*filesystem_writer*free_bits*) *(.text.*filesystem_writer*set_place*) *(.text.*filesystem_writer*exfat*) *(.text.*filesystem_writer*publish_set*) *(.text.*filesystem_writer*clear*) *(.text.*filesystem_writer*change*) *(.text.*filesystem_writer*take_clusters*) *(.text.*filesystem_writer*write_links*) }
  .catalog 0xf335b0 : { *(.text.*18filesystem_catalog*) *(.text.*16filesystem_mount*) *(.text.*17filesystem_tables*) *(.text.*17filesystem_permit*) }
  .exfat 0xf3e6f0 : { *(.text.*21filesystem_exfat_save*) *(.text.*16filesystem_exfat*) }
  .writer 0xf69c60 : { *(.text.*17filesystem_writer*) }
  .body 0xf9ed44 : { *(.text*) *(.rodata*) }
  .data : { *(.data*) *(.got*) }
  .bss : { *(.bss*) *(COMMON) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.eh_frame*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}
ASSERT(ADDR(.question) + SIZEOF(.question) <= 0xf08c00, "the entries leave the create's piece")
ASSERT(ADDR(.state) + SIZEOF(.state) <= 0xf28e38, "the state leaves its piece")
ASSERT(ADDR(.stock) + SIZEOF(.stock) <= 0xf2c940, "the open and the close leave their piece")
ASSERT(ADDR(.exfat) + SIZEOF(.exfat) <= 0xf40f88, "the exFAT parts leave their piece")
ASSERT(ADDR(.writer_exfat) + SIZEOF(.writer_exfat) <= 0xf32508, "the exFAT writer leaves its piece")
ASSERT(ADDR(.catalog) + SIZEOF(.catalog) <= 0xf37854, "the catalog leaves its piece")
ASSERT(ADDR(.writer) + SIZEOF(.writer) <= 0xf6c8fc, "the writer leaves its piece")
ASSERT(ADDR(.body) + SIZEOF(.body) <= 0xfa2e58, "the code leaves its piece")
ASSERT(SIZEOF(.data) == 0 && SIZEOF(.bss) == 0, "the unit has other writable statics")
