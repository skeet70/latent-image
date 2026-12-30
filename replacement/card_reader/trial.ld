ENTRY(xm1_card_reader_open)
card_reader_volume_read = 0x700cd8;
card_reader_volume_of = 0x7021b0;
card_reader_stock_open_rest = 0x701638;
SECTIONS {
  .open_branch 0x701634 : { KEEP(*(.text.card_reader_open_branch)) }
  /* Three pieces of Root's old code. */
  .support 0xf26000 : { *compiler_builtins*(.text*) *(.text.*4core3str*) }
  .body 0xf9ed44 : { *(.text*) }
  .constants 0xf25788 : { *(.rodata*) }
  .state 0xf69c60 : { KEEP(*(.state.*)) }
  .data : { *(.data*) *(.got*) }
  .bss : { *(.bss*) *(COMMON) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.eh_frame*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}
ASSERT(ADDR(.body) + SIZEOF(.body) <= 0xfa2e58, "the code leaves its piece")
ASSERT(ADDR(.constants) + SIZEOF(.constants) <= ADDR(.support) && ADDR(.support) + SIZEOF(.support) <= 0xf28e38, "the constants leave their piece")
ASSERT(ADDR(.state) + SIZEOF(.state) <= 0xf6c8fc, "the state leaves its piece")
ASSERT(SIZEOF(.open_branch) == 4 && SIZEOF(.data) == 0 && SIZEOF(.bss) == 0, "the trial has other writable statics")
