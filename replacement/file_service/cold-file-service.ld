ENTRY(xm1_file_service_entry_media_task)
INCLUDE cold-file-service-symbols.ld

MEMORY {
  INCLUDE fixed-memory.ld
  INCLUDE retired-memory.ld
}

/* vectors-a.ld asserts it. Only the link with KD4c's step calls it. */
PROVIDE(xm1_vector_after_write = 0x459c8);
PROVIDE(xm1_kernel_clean_data = 0x4263c);

SECTIONS {
  /* The journal's copy in the card area, in the bank's free bytes: its checks before the interface's and the settings
     unit's switches from 0xaecdb0, with one entry that the full body has no room for, the copy before the persistence
     guard's unit at 0xaef000. First, so that `.text` does not take them. */
  .text.card_area 0xaecac0 : {
    *(.text.*xm1_settings_file* .text._RNv*journal_area13is_generation* .text.xm1_file_service_write_async)
    . = ALIGN(4);
  } > OWNED_FIXED
  .text.journal_area 0xaee8b0 : {
    *(.text.*journal_area* .text.*journal_writer6copied)
    . = ALIGN(4);
  } > OWNED_FIXED
  INCLUDE retired.ld
  .bss.file_receipt 0xadff20 (NOLOAD) : {
    KEEP(*(.bss.XM1_COLD_FILE_RECEIPT))
  } > OWNED_FIXED
  .text 0xae0000 : {
    __fixed_body_start = .;
    KEEP(*(.text.xm1_file_service_media_task))
    *(.text .text.*)
  } > OWNED_FIXED
  .rodata ALIGN(ADDR(.text) + SIZEOF(.text), 8) : {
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
        && (SIZEOF(.bss.journal_writer) == 0x1040 || SIZEOF(.bss.journal_writer) == 0x18b0)
        && __fixed_body_end <= ADDR(.bss.journal_writer)),
       "cold file service journal writer storage changed")
ASSERT(ADDR(.text.card_area) + SIZEOF(.text.card_area) <= 0xaecdb0
       && ADDR(.bss.journal_writer) + SIZEOF(.bss.journal_writer) <= ADDR(.text.journal_area)
       && ADDR(.text.journal_area) + SIZEOF(.text.journal_area) <= 0xaef000, "the journal's copy leaves its extents")
ASSERT(xm1_file_service_media_task == __fixed_body_start, "the startup check must enter the media task")
ASSERT(__fixed_body_end <= 0xaea000, "cold file service reaches the display unit")
ASSERT(__fixed_body_end <= ORIGIN(OWNED_FIXED) + LENGTH(OWNED_FIXED), "cold file service leaves the bank")
