ENTRY(xm1_picture_open)
create_stock_open_rest = 0x701638;
create_search_fat = 0x7044f4;
create_search_exfat = 0x707644;
create_folder_page = 0x709390;
create_next_cluster = 0x708554;
create_cluster_used = 0x70a4dc;
create_cluster_sector = 0x702444;
picture_volume_read = 0x700cd8;
picture_volume_write = 0x700d20;
picture_volume_of = 0x7021b0;
picture_volume_state = 0x705688;
picture_write_cache = 0x720db8;
picture_drop_cache = 0x720064;
picture_now = 0x7022ec;
picture_time_of = 0x70220c;
picture_stock_write_rest = 0x6ff004;
picture_stock_seek_rest = 0x6ff13c;
picture_stock_close_entry_rest = 0x6ffb14;
picture_stock_close_named_rest = 0x6ffdd0;
picture_stock_close_rest = 0x6ffff8;
picture_stock_release_rest = 0x703f98;
picture_stock_folder_rest = 0x701e1c;
picture_erase_folder_rest = 0x6ff2b8;
picture_erase_next_rest = 0x6ff5f0;
picture_stock_erase_rest = 0x6ff850;
picture_format_rest = 0x70e1c8;
picture_format_guarded_rest = 0x70e32c;
picture_make_folder_rest = 0x702e34;
picture_card_start_rest = 0x6faa3c;
SECTIONS {
  .at_6faa38 0x6faa38 : { KEEP(*(.entry.6faa38)) }
  .at_6ff000 0x6ff000 : { KEEP(*(.entry.6ff000)) }
  .at_6ff138 0x6ff138 : { KEEP(*(.entry.6ff138)) }
  .at_6ff2b4 0x6ff2b4 : { KEEP(*(.entry.6ff2b4)) }
  .at_6ff5ec 0x6ff5ec : { KEEP(*(.entry.6ff5ec)) }
  .at_6ff84c 0x6ff84c : { KEEP(*(.entry.6ff84c)) }
  .at_6ffb10 0x6ffb10 : { KEEP(*(.entry.6ffb10)) }
  .at_6ffdcc 0x6ffdcc : { KEEP(*(.entry.6ffdcc)) }
  .at_6ffff4 0x6ffff4 : { KEEP(*(.entry.6ffff4)) }
  .at_701634 0x701634 : { KEEP(*(.entry.701634)) }
  .search_fat 0x7018ec : { KEEP(*(.text.create_search_calls)) }
  .search_exfat 0x7018fc : { KEEP(*(.text.create_search_calls_exfat)) }
  .at_701e18 0x701e18 : { KEEP(*(.entry.701e18)) }
  .at_702e30 0x702e30 : { KEEP(*(.entry.702e30)) }
  .at_703f94 0x703f94 : { KEEP(*(.entry.703f94)) }
  .at_70e1c4 0x70e1c4 : { KEEP(*(.entry.70e1c4)) }
  .at_70e328 0x70e328 : { KEEP(*(.entry.70e328)) }
  /* Pieces of Root's old code. */
  .erase_entry 0xf2cb3c : { *(.text.*erase_stock*) *(.text.*5chain9uncrossed*) *(.text.xm1_picture_erase) *(.text.*17filesystem_survey*) }
  .erase 0xf643a4 : { *(.text.*xm1_card_create5erase*) *(.text.*xm1_card_create5chain*) *(.text.*4core3str*) *(.text.*4core5slice*) }
  .question 0xf07de8 : { KEEP(*(.text.xm1_card_name_free)) *(.text.picture_*) *(.text.create_*) *(.text.xm1_create_*) *(.text.xm1_picture_*) KEEP(*(.data.guard)) KEEP(*(.data.guard_created)) }
  .state 0xf257a0 : { KEEP(*(.state.stop)) KEEP(*(.state.lost)) KEEP(*(.state.order)) KEEP(*(.state.*)) }
  .catalog 0xf335b0 : { *(.text.*18filesystem_catalog*) *(.text.*16filesystem_mount*) *(.text.*picture_stock7mounted*) *(.text.*17filesystem_tables*) *(.text.*17filesystem_permit*) }
  .writer 0xf69c60 : { *(.text.*17filesystem_writer*) *(.text.*xm1_card_create8identity*) }
  .body 0xf9ed44 : { *(.text*) *(.rodata*) }
  .data : { *(.data*) *(.got*) }
  .bss : { *(.bss*) *(COMMON) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.eh_frame*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}
ASSERT(ADDR(.question) + SIZEOF(.question) <= 0xf08c00, "the entries leave the create's piece")
ASSERT(ADDR(.state) + SIZEOF(.state) <= 0xf28e38, "the state leaves its piece")
ASSERT(ADDR(.catalog) + SIZEOF(.catalog) <= 0xf37854, "the catalog leaves its piece")
ASSERT(ADDR(.writer) + SIZEOF(.writer) <= 0xf6c8fc, "the writer leaves its piece")
picture_erase_order_place = 0xf257b4;
ASSERT(picture_erase_order == picture_erase_order_place, "the player looks for the order there")
ASSERT(ADDR(.erase) + SIZEOF(.erase) <= 0xf66000 && ADDR(.erase_entry) + SIZEOF(.erase_entry) <= 0xf2e67c, "the erase leaves its pieces")
ASSERT(ADDR(.body) + SIZEOF(.body) <= 0xfa2e58, "the code leaves its piece")
ASSERT(SIZEOF(.data) == 0 && SIZEOF(.bss) == 0, "the unit has other writable statics")
