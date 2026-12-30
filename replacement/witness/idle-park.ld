/* The idle-level stores (idle-park.S), behind the bounded waits' code (witness-spin.ld). */
ENTRY(xm1_idle_fault)

/* In the bounded waits' loop, the same in every image with them. */
xm1_spin_read_timer = 0xb2802c;
xm1_spin_after_count = 0xb28070;

SECTIONS
{
  .idle 0xb28600 : { KEEP(*(.text.idle_park)) . = ALIGN(4); }
  .forbidden (NOLOAD) : { *(.text .text.* .rodata .rodata.* .data .data.* .bss .bss.* COMMON) }

  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.comment) *(.debug*) *(.note*) }
}

ASSERT(xm1_idle_fault == 0xb28600 && xm1_idle_fault_tail == 0xb28634 && xm1_idle_wait == 0xb28684, "an entry moved")
ASSERT(SIZEOF(.idle) <= 0x200, "the stores leave their bank")
ASSERT(SIZEOF(.forbidden) == 0, "unplaced code or data")
