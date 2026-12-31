ENTRY(xm1_save_facade)
SECTIONS {
  .entry 0xe518c0 : { KEEP(*(.text.save_entry_facade)) }
  /* A piece of Root's old code, behind the create that never overwrites. */
  .body 0xf09100 : { *(.text*) *(.rodata*) }
  .data : { *(.data*) *(.got*) }
  .bss : { *(.bss*) *(COMMON) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.eh_frame*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}
ASSERT(SIZEOF(.entry) == 4, "the branch at the facade's entry is missing")
ASSERT(ADDR(.body) + SIZEOF(.body) <= 0xf09594, "the body leaves its piece")
ASSERT(SIZEOF(.data) == 0 && SIZEOF(.bss) == 0, "the facade has writable statics")
