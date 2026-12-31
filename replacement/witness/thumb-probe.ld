/* The Thumb probe, at the end of the check's bank (witness-check.ld `xm1_thumb_probe`). */
ENTRY(xm1_thumb_probe)

SECTIONS
{
  .probe 0xb29780 : { KEEP(*(.text.thumb_probe)) . = ALIGN(4); }
  .forbidden (NOLOAD) : { *(.text .text.* .rodata .rodata.* .data .data.* .bss .bss.* COMMON) }

  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.comment) *(.debug*) *(.note*) }
}

ASSERT(xm1_thumb_probe == 0xb29780, "the probe moved")
ASSERT(SIZEOF(.probe) <= 0x80, "the probe reaches the word tables")
ASSERT(SIZEOF(.forbidden) == 0, "unplaced code or data")
