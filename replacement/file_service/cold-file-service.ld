ENTRY(xm1_file_service_entry_media_task)
INCLUDE cold-file-service-symbols.ld

MEMORY {
  INCLUDE fixed-memory.ld
  INCLUDE retired-memory.ld
}

SECTIONS {
  INCLUDE retired.ld
  .bss.file_receipt 0xadff20 (NOLOAD) : {
    KEEP(*(.bss.XM1_COLD_FILE_RECEIPT))
  } > OWNED_FIXED
  .text 0xae0000 : {
    __fixed_body_start = .;
    *(.text .text.*)
  } > OWNED_FIXED
  .rodata ALIGN(8) : {
    *(.rodata .rodata.* .data.rel.ro .data.rel.ro.*)
    . = ALIGN(4);
    __fixed_body_end = .;
  } > OWNED_FIXED
  .bss.journal_probe 0xaed000 (NOLOAD) : {
    KEEP(*(.bss.XM1_JOURNAL_PROBE_PAGES))
    KEEP(*(.bss.XM1_JOURNAL_PROBE_RECEIPT))
  } > OWNED_FIXED
  .bss.journal_writer 0xaed000 (NOLOAD) : {
    KEEP(*(.bss.XM1_JOURNAL_WRITER_PAGE))
    KEEP(*(.bss.XM1_JOURNAL_WRITER_RECEIPT))
    KEEP(*(.bss.XM1_JOURNAL_RING))
  } > OWNED_FIXED
  .data : { *(.data .data.*) } > OWNED_FIXED
  .bss (NOLOAD) : { *(.bss .bss.*) *(COMMON) } > OWNED_FIXED
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) }
}
ASSERT(SIZEOF(.data) == 0 && SIZEOF(.bss) == 0, "cold file service contains mutable link state")
ASSERT(SIZEOF(.bss.file_receipt) == 0 || SIZEOF(.bss.file_receipt) == 96, "cold file service receipt layout changed")
ASSERT(SIZEOF(.bss.journal_probe) == 0 ||
       (SIZEOF(.bss.journal_probe) == 8208 && __fixed_body_end <= ADDR(.bss.journal_probe)),
       "cold file service journal probe storage changed")
ASSERT(SIZEOF(.bss.journal_writer) == 0 ||
       (SIZEOF(.bss.journal_probe) == 0
        && (SIZEOF(.bss.journal_writer) == 0x1040 || SIZEOF(.bss.journal_writer) == 0x1c40)
        && __fixed_body_end <= ADDR(.bss.journal_writer)),
       "cold file service journal writer storage changed")
ASSERT(__fixed_body_end <= ORIGIN(OWNED_FIXED) + LENGTH(OWNED_FIXED), "cold file service leaves the bank")
