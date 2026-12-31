ENTRY(card_reader_probe_mount)
card_reader_volume_read = 0x700cd8;
SECTIONS {
  /* Outside the fixed bank, which the suite would map a second time. */
  . = 0xc00000;
  .text : { KEEP(*(.text.card_reader_probe_*)) *(.text*) }
  .rodata : ALIGN(4) { *(.rodata*) }
  .data : { *(.data*) *(.got*) }
  .bss : { *(.bss*) *(COMMON) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.eh_frame*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}
ASSERT(SIZEOF(.data) == 0 && SIZEOF(.bss) == 0, "the reader has writable statics")
