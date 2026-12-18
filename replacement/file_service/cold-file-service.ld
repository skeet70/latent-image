ENTRY(xm1_file_service_entry_media_task)
INCLUDE cold-file-service-symbols.ld

MEMORY {
  INCLUDE fixed-memory.ld
  INCLUDE retired-memory.ld
}

SECTIONS {
  INCLUDE retired.ld
  .text 0xae0000 : {
    __fixed_body_start = .;
    *(.text .text.*)
  } > OWNED_FIXED
  .rodata ALIGN(4) : {
    *(.rodata .rodata.* .data.rel.ro .data.rel.ro.*)
    . = ALIGN(4);
    __fixed_body_end = .;
  } > OWNED_FIXED
  .data : { *(.data .data.*) } > OWNED_FIXED
  .bss (NOLOAD) : { *(.bss .bss.*) *(COMMON) } > OWNED_FIXED
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) }
}
ASSERT(SIZEOF(.data) == 0 && SIZEOF(.bss) == 0, "cold file service contains mutable link state")
ASSERT(__fixed_body_end <= ORIGIN(OWNED_FIXED) + LENGTH(OWNED_FIXED), "cold file service leaves the bank")
