ENTRY(xm1_c1_guard_write_physical_blocks)
MEMORY { INCLUDE fixed-memory.ld }
PHDRS {
  code PT_LOAD FLAGS(5);
  bank PT_LOAD FLAGS(6);
}
SECTIONS {
  .text 0x00acb400 : {
    __rtb4_guard_start = .;
    *(.text .text.*)
    *(.rodata .rodata.* .data.rel.ro .data.rel.ro.*)
    __rtb4_guard_code_end = .;
  } > OWNED_FIXED :code
  .guard_lanes 0x00acf000 : {
    KEEP(*(.data.rtb4_guard_lanes))
  } > OWNED_FIXED :bank
  .guard_stacks 0x00acf400 : {
    KEEP(*(.data.rtb4_guard_stacks))
    __rtb4_guard_end = .;
  } > OWNED_FIXED :bank
  .unplaced_data : { *(.data .data.*) } > OWNED_FIXED
  .unplaced_bss (NOLOAD) : { *(.bss .bss.*) *(COMMON) } > OWNED_FIXED
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) }
}
ASSERT(__rtb4_guard_code_end <= 0x00acf000, "RTB4 guard code overlaps its lanes")
ASSERT(XM1_RTB4_GUARD_LANES == 0x00acf000 && SIZEOF(.guard_lanes) == 1024, "RTB4 guard lane layout changed")
ASSERT(XM1_C1_GUARD_STACKS == 0x00acf400 && SIZEOF(.guard_stacks) == 1024, "RTB4 guard stack layout changed")
ASSERT(__rtb4_guard_end == 0x00acf800, "RTB4 guard exceeded its reservation")
ASSERT(SIZEOF(.unplaced_data) == 0 && SIZEOF(.unplaced_bss) == 0, "RTB4 guard carries unplaced writable state")
