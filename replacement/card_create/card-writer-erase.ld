/* The photo writer with the owned erase. */
INCLUDE card-writer-entries.ld
picture_stock_erase_rest = 0x6ff850;
SECTIONS {
  /* Pieces of Root's old code. */
  .erase_entry 0xf2cb3c : { KEEP(*(.erase_order)) *(.text.*erase_stock*) *(.text.xm1_picture_erase) *(.text.*5chain9uncrossed*) *(.text.*17filesystem_survey*) }
  .erase 0xf643a4 : { *(.text.*xm1_card_create5erase*) *(.text.*xm1_card_create5chain*) *(.text.*4core3str*) *(.text.*4core5slice*) }
}
INCLUDE card-writer-pieces.ld
ASSERT(picture_erase_order == 0xf2cb3c, "the player looks for the order there")
ASSERT(ADDR(.erase) + SIZEOF(.erase) <= 0xf66000 && ADDR(.erase_entry) + SIZEOF(.erase_entry) <= 0xf2e67c, "the erase leaves its pieces")
