ENTRY(xm1_next_name_settle)
next_name_prepare = 0x70fbfc;
next_name_free = 0xf07de8;
next_name_numbers = 0x70fb68;
next_name_refresh_snapshot = 0x712b4c;
next_name_fill = 0x43550;
SECTIONS {
  .scan_call 0x71a818 : { KEEP(*(.text.next_name_scan_call)) }
  /* A piece of Root's old code, between the card writer and the save facade. */
  .settle 0xf08c00 : { KEEP(*(.text.xm1_next_name_settle)) }
  .body 0xf08f00 : { KEEP(*(.text.xm1_next_name_state)) *(.text*) *(.rodata*) *(.data*) *(.bss*) }
  .data : { *(.data*) *(.got*) }
  .bss : { *(.bss*) *(COMMON) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.eh_frame*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}
ASSERT(ADDR(.settle) + SIZEOF(.settle) <= 0xf08f00, "the check reaches the body")
ASSERT(SIZEOF(.scan_call) == 4, "the scan's changed word is missing")
ASSERT(ADDR(.body) + SIZEOF(.body) <= 0xf09100, "the body leaves its piece")
ASSERT(SIZEOF(.data) == 0 && SIZEOF(.bss) == 0, "the unit has writable statics outside its body")
