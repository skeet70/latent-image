ENTRY(xm1_create_open)
create_stock_open_rest = 0x701638;
create_search_fat = 0x7044f4;
create_search_exfat = 0x707644;
create_folder_page = 0x709390;
create_next_cluster = 0x708554;
create_cluster_used = 0x70a4dc;
create_cluster_sector = 0x702444;
SECTIONS {
  .open_branch 0x701634 : { KEEP(*(.text.create_open_branch)) }
  .search_fat 0x7018ec : { KEEP(*(.text.create_search_calls)) }
  .search_exfat 0x7018fc : { KEEP(*(.text.create_search_calls_exfat)) }
  /* A piece of Root's old code, free once an image with trap words there has passed. */
  .body 0xf07de8 : { KEEP(*(.text.xm1_card_name_free)) *(.text*) *(.rodata*) . = ALIGN(4); KEEP(*(.data.guard)) KEEP(*(.data.guard_created)) }
  .data : { *(.data*) *(.got*) }
  .bss : { *(.bss*) *(COMMON) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.eh_frame*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}
ASSERT(SIZEOF(.open_branch) == 4 && SIZEOF(.search_fat) == 4 && SIZEOF(.search_exfat) == 4, "a changed word of stock's open is missing")
ASSERT(ADDR(.body) + SIZEOF(.body) <= 0xf09594, "the body leaves its piece")
ASSERT(SIZEOF(.data) == 0 && SIZEOF(.bss) == 0, "the unit has other writable statics")
