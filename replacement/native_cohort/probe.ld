ENTRY(xm1_compare)
SECTIONS {
  . = 0xc00000;
  .text : { *(.text*) }
  .rodata : ALIGN(4) { *(.rodata*) }
  .data : { *(.data*) *(.got*) }
  .bss 0xc10000 (NOLOAD) : { *(.bss*) *(COMMON) }
  probe_state_end = .;
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.eh_frame*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}
ASSERT(SIZEOF(.data) == 0, "the probe has initialised state")
