/* For the comparison only: the lens watch links `src/supply.rs` when it is ours. The place is inside stock's lens watch. */
OUTPUT_FORMAT("elf32-littlearm")
OUTPUT_ARCH(arm)
xm1_lens_power_mask = 0x42574;
xm1_lens_power_unmask = 0x4257c;
xm1_lens_power_delay = 0x723ce8;
SECTIONS {
  .text 0x6c2f00 : { KEEP(*(.entries)) *(.text .text.* .rodata .rodata.*) }
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}
ASSERT(SIZEOF(.forbidden) == 0, "the lens supply has no state")
