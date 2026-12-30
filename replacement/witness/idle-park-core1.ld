/* The motors' stop in the wait loop of core 1's witness (idle-park-core1.S), behind the idle-level stores (idle-park.ld). */
ENTRY(xm1_idle_own_wait)

/* In that loop, the same in every image with it. */
xm1_core1_read_timer = 0xb2a09c;
xm1_core1_after_count = 0xb2a0e4;

SECTIONS
{
  .idle 0xb28780 : { KEEP(*(.text.idle_park_core1)) . = ALIGN(4); }
  .forbidden (NOLOAD) : { *(.text .text.* .rodata .rodata.* .data .data.* .bss .bss.* COMMON) }

  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.comment) *(.debug*) *(.note*) }
}

ASSERT(xm1_idle_own_wait == 0xb28780 && SIZEOF(.idle) <= 0x40, "the stop leaves its place")
ASSERT(SIZEOF(.forbidden) == 0, "unplaced code or data")
