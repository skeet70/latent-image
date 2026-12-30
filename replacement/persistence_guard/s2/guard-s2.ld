ENTRY(xm1_c1_guard_fifo_control)
MEMORY {
  INCLUDE fixed-memory.ld
}
PHDRS {
  code PT_LOAD FLAGS(5);
  ro PT_LOAD FLAGS(4);
  zero PT_LOAD FLAGS(6);
  trace PT_LOAD FLAGS(6);
}
SECTIONS {
  .text __guard_link_base : {
    __guard_body_start = .;
    *(.text .text.*)
  } > OWNED_FIXED :code
  .rodata ALIGN(4) : {
    *(.rodata .rodata.* .data.rel.ro .data.rel.ro.*)
    . = ALIGN(8);
  } > OWNED_FIXED :ro
  .bss.guard (NOLOAD) : ALIGN(8) {
    __guard_bss_start = .;
    *(.bss.XM1_C1_GUARD_STACKS)
    . = ALIGN(4);
    __guard_body_end = .;
  } > OWNED_FIXED :zero
  .bss.playback_trace 0xad9000 (NOLOAD) : {
    *(.bss.XM1_TRACE)
  } > OWNED_FIXED :trace
  .data : { *(.data .data.*) } > OWNED_FIXED
  .bss (NOLOAD) : { *(.bss .bss.*) *(COMMON) } > OWNED_FIXED
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) }
}
ASSERT(SIZEOF(.data) == 0 && SIZEOF(.bss) == 0, "S2 guard link carries writable link state outside its stacks")
ASSERT(SIZEOF(.bss.playback_trace) == 0x6f00, "S2 guard trace instance differs from playback's")
ASSERT(SIZEOF(.bss.guard) == 1024, "S2 guard stacks changed")
ASSERT(ADDR(.bss.guard) + SIZEOF(.bss.guard) <= 0xaf1000, "S2 guard reaches the display storage (xm1_trace_wire::display_storage::BASE)")
