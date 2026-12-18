ENTRY(xm1_playback_source_entry)
MEMORY {
  INCLUDE fixed-memory.ld
}
PHDRS {
  code PT_LOAD FLAGS(5);
  ro PT_LOAD FLAGS(4);
}
SECTIONS {
  .text 0xad3300 : {
    __cold_playback_start = .;
    *(.text .text.*)
  } > OWNED_FIXED :code
  .rodata ALIGN(4) : {
    *(.rodata .rodata.* .data.rel.ro .data.rel.ro.*)
    . = ALIGN(4);
    __cold_playback_end = .;
  } > OWNED_FIXED :ro
  .data : { *(.data .data.*) } > OWNED_FIXED
  .bss (NOLOAD) : { *(.bss .bss.*) *(COMMON) } > OWNED_FIXED
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) }
}
ASSERT(SIZEOF(.data) == 0 && SIZEOF(.bss) == 0, "cold JPEG component contains writable link state")
ASSERT(__cold_playback_end <= ORIGIN(OWNED_FIXED) + LENGTH(OWNED_FIXED), "cold JPEG component leaves the bank")
