/* The photo writer with the owned erase. */
INCLUDE card-writer-entries.ld
picture_stock_erase_rest = 0x6ff850;
SECTIONS {
  /* Pieces of Root's old code. */
  .erase_check 0xf290a4 : { *(.text.*filesystem_writer*fat_place*) *(.text.*5chain9uncrossed*) *(.text.*5chain14single_entries*) *(.text.*5erase21another_starts_inside*) *(.text.*17filesystem_survey*) *(.text.*xm1_card_create8identity*) *(.text.*4core3str*) *(.text.*4core5slice*) }
  .erase_entry 0xf2cb3c : { KEEP(*(.erase_order)) *(.text.*erase_stock*) *(.text.xm1_picture_erase) *(.text.*5erase8describe*) }
  .erase 0xf643a4 : { *(.text.*xm1_card_create5erase*) *(.text.*xm1_card_create5chain*) }
}
INCLUDE card-writer-pieces.ld
ASSERT(picture_erase_order == 0xf2cb3c, "the player looks for the order there")
ASSERT(ADDR(.erase_check) + SIZEOF(.erase_check) <= 0xf2ac70 && ADDR(.erase_entry) + SIZEOF(.erase_entry) <= 0xf2e67c && ADDR(.erase) + SIZEOF(.erase) <= 0xf66000, "the erase leaves its pieces")
