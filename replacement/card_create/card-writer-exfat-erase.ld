/* The photo writer for both kinds of cards with the owned erase. For an image with stock's Wi-Fi closed. */
picture_write_bitmap = 0x70a5b4;
exfat_folders = 0x1295800;
exfat_folders_end = 0x1297300;
INCLUDE card-writer-entries.ld
picture_stock_erase_rest = 0x6ff850;
SECTIONS {
  /* A piece of Root's old code, and pieces of the closed Wi-Fi's. */
  .erase_entry 0xf2cb3c : { KEEP(*(.erase_order)) *(.text.*erase_stock*) *(.text.xm1_picture_erase) }
  .erase_check 0x1294400 : { *(.text.*5chain9uncrossed*) *(.text.*17filesystem_survey*) *(.text.*xm1_card_create8identity*) *(.text.*4core3str*) *(.text.*4core5slice*) *(.text._RNvNtCs*13picture_stock7time_at) }
  .erase_exfat 0x1292900 : { *(.text.*xm1_card_create5exfat*) }
  .erase 0x1290100 : { *(.text.*xm1_card_create5erase*) *(.text.*xm1_card_create5chain*) }
}
INCLUDE card-writer-exfat-pieces.ld
ASSERT(picture_erase_order == 0xf2cb3c, "the player looks for the order there")
ASSERT(ADDR(.erase_entry) + SIZEOF(.erase_entry) <= 0xf2e67c && ADDR(.erase) + SIZEOF(.erase) <= 0x1292900 && ADDR(.erase_exfat) + SIZEOF(.erase_exfat) <= 0x1294400 && ADDR(.erase_check) + SIZEOF(.erase_check) <= 0x1295800, "the erase leaves its pieces")
