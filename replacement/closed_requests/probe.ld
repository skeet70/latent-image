ENTRY(xm1_probe_walk)
stock_wireless_event = 0x12142f8;
probe_refused_network = 0x13eb3fc;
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
