/* The initialize, remove and tick bodies start at their entries; insert keeps a four-byte veneer. */
SECTIONS {
  .from_initialize : {
    KEEP(*(.text.timer_body_initialize))
    KEEP(*(.text.timer_body_insert))
    *(.text.timer_repair_after_removal)
    *(.text.timer_sift_down)
    __from_initialize_end = .;
    . = ORIGIN(from_initialize) + LENGTH(from_initialize);
  } > from_initialize =0xf000f0e7
  .timer_insert : { KEEP(*(.text.timer_insert)) } > timer_insert
  .after_insert : {
    *(.text.timer_progress_refuse)
    __after_insert_end = .;
    . = ORIGIN(after_insert) + LENGTH(after_insert);
  } > after_insert =0xf000f0e7
  .from_remove : {
    KEEP(*(.text.timer_body_remove))
    *(.text.timer_sift_up)
    __from_remove_end = .;
    . = ORIGIN(from_remove) + LENGTH(from_remove);
  } > from_remove =0xf000f0e7
  .from_tick : {
    KEEP(*(.text.timer_body_tick))
    *(.text.timer_finish)
    __from_tick_end = .;
    . = ORIGIN(from_tick) + LENGTH(from_tick);
    __timer_module_end = .;
  } > from_tick =0xf000f0e7
  .forbidden (NOLOAD) : { *(.text.* .rodata .rodata.* .data .data.* .bss .bss.* COMMON) } > from_tick
  .ARM.attributes 0 : { *(.ARM.attributes) }
  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx .ARM.exidx.* .ARM.extab .ARM.extab.* .comment .note .note.*) }
}

ASSERT(SIZEOF(.timer_insert) == 4, "insert veneer size differs")
ASSERT(__from_initialize_end <= ORIGIN(from_initialize) + LENGTH(from_initialize), "initializer span overflows")
ASSERT(__after_insert_end <= ORIGIN(after_insert) + LENGTH(after_insert), "insert gap overflows")
ASSERT(__from_remove_end <= ORIGIN(from_remove) + LENGTH(from_remove), "remove span overflows")
ASSERT(__from_tick_end <= ORIGIN(from_tick) + LENGTH(from_tick), "tick span overflows")
ASSERT(SIZEOF(.forbidden) == 0, "unplaced code or writable data")
