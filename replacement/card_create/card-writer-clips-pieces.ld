SECTIONS {
  /* Pieces of Root's old code. */
  .clips 0xf01c48 : { *(.text.*17filesystem_writer4clip*) *(.text.xm1_picture_open) *(.text.*21filesystem_exfat_save5place*) }
  .question 0xf07de8 : { KEEP(*(.text.xm1_card_name_free)) *(.text.picture_*) *(.text.create_*) *(.text.xm1_create_*) *(.text.xm1_picture_*) KEEP(*(.data.guard)) KEEP(*(.data.guard_created)) }
  .write_gate picture_write_gate_address : { KEEP(*(.text.write_gate)) }
  .exfat_check 0xf1d770 : { *(.text.*17filesystem_writer6record*) *(.text.*17filesystem_writer7spelled*) *(.text.*21filesystem_exfat_save5check*) *(.text.*21filesystem_exfat_save*7Checked*) *(.text.*21filesystem_exfat_save*8FreeBits*) *(.text.*21filesystem_exfat_save4room*) *(.text.*21filesystem_exfat_save3set*) }
  .writer_exfat 0xf22960 : { *(.text.*filesystem_writer*write_folder*) *(.text.*filesystem_writer*create_folder*) *(.text.*filesystem_writer*fresh*) *(.text.*filesystem_writer*find_growth*) *(.text.*filesystem_writer*lengthen*) *(.text.*filesystem_writer*take_target*) *(.text.*filesystem_writer*start_at_root*) *(.text.*filesystem_writer*_dcim*) *(.text.*filesystem_writer*find_cluster*) *(.text.*filesystem_writer*publish_folder*) *(.text.*filesystem_writer*exfat*) *(.text.*filesystem_writer*clear*) *(.text.*filesystem_writer*change*) *(.text.*filesystem_writer*mark_clusters*) *(.text.*filesystem_writer*write_links*) }
  .exfat 0xf2421c : { *(.text.*filesystem_writer*fat_place*) *(.text.*16filesystem_exfat*) *(.text.*21filesystem_exfat_save*) }
  .state 0xf257a0 : { KEEP(*(.state.stop)) KEEP(*(.state.lost)) KEEP(*(.state.*)) }
  .stock 0xf290a4 : { *(.text.*filesystem_writer*4Work4grow*) *(.text.*filesystem_writer*start_look*) *(.text.*filesystem_writer*look_for_names*) *(.text.*filesystem_writer*check_dots*) *(.text.*filesystem_writer*4look*) *(.text.*17filesystem_writer3put*) *(.text.*filesystem_writer*13PictureWriter5begin*) *(.text._RNvNtCs*13picture_stock4open) *(.text._RNvNtCs*13picture_stock5check) *(.text._RNvNtCs*13picture_stock7mounted) *(.text._RNvNtCs*13picture_stock4lost) *(.text._RNvNtCs*13picture_stock11make_folder) *(.text.*filesystem_writer*free_bits*) *(.text.*filesystem_writer*publish_set*) }
  .catalog 0xf335b0 : { *(.text.*18filesystem_catalog*) *(.text.*16filesystem_mount*) *(.text.*17filesystem_tables*) *(.text.*17filesystem_permit*) }
  .writer 0xf69c60 : { *(.text.*17filesystem_writer*) *(.text._RNvNtCs*13picture_stock9may_write) *(.text._RNvNtCs*13picture_stock7time_at) }
  .body 0xf9ed44 : { *(.text*) *(.rodata*) }
  .data : { *(.data*) *(.got*) }
  .bss : { *(.bss*) *(COMMON) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.eh_frame*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}
ASSERT(ADDR(.clips) + SIZEOF(.clips) <= 0xf030a8, "the clip calls leave their piece")
ASSERT(ADDR(.question) + SIZEOF(.question) <= ADDR(.write_gate), "the entries leave the create's piece")
ASSERT(ADDR(.state) + SIZEOF(.state) <= 0xf28e38, "the state leaves its piece")
ASSERT(ADDR(.exfat) + SIZEOF(.exfat) <= 0xf25728, "the exFAT folders leave their piece")
ASSERT(ADDR(.exfat_check) + SIZEOF(.exfat_check) <= 0xf1ed80, "the exFAT check leaves its piece")
ASSERT(ADDR(.stock) + SIZEOF(.stock) <= 0xf2ac70, "the open leaves its piece")
ASSERT(ADDR(.writer_exfat) + SIZEOF(.writer_exfat) <= 0xf24088, "the exFAT writer leaves its piece")
ASSERT(ADDR(.catalog) + SIZEOF(.catalog) <= 0xf37854, "the catalog leaves its piece")
ASSERT(ADDR(.writer) + SIZEOF(.writer) <= 0xf6c8fc, "the writer leaves its piece")
ASSERT(ADDR(.body) + SIZEOF(.body) <= 0xfa2e58, "the code leaves its piece")
ASSERT(SIZEOF(.data) == 0 && SIZEOF(.bss) == 0, "the unit has other writable statics")
