ENTRY(card_entry_read)
card_current_task = 0x723cb8;
card_clear_events = 0x724638;
card_set_events = 0x724558;
card_wait_events = 0x7243a8;
card_attach_interrupt = 0x64e918;
card_detach_interrupt = 0x64eb20;
card_clean_invalidate_cache = 0x42634;
card_copy = 0x722054;
card_sleep = 0x6ee51c;
card_delay = 0x6ee3a8;
card_clock = 0x6f42d4;
card_task_priority = 0x6fae80;
SECTIONS {
  .compiler_builtins 0 : { *compiler_builtins*(.text* .rodata* .data* .bss*) }
  .entry_read 0x6f4910 : { KEEP(*(.text.card_entry_read)) *(.text.card_incidents) *(.text.*sectors8transfer*) }
  /* The file service's retired workers keep their entry branches at 0x718de4 and 0x719098. */
  .interrupt 0x718de8 : { *(.text.*xm1_card_interrupt*) *(.text.*poll_ready*) *(.text.*endangers_root*) }
  .entry_write 0x6f45d4 : { KEEP(*(.text.card_entry_write)) *(.text.xm1_card_write) *(.text.*sectors*transfer_with_retries*) *(.text.*ask_status*) *(.text.*sectors*reset*) *(.text.*await_ready*) }
  .body 0x71909c : { *(.text*) *(.rodata*) }
  .data : { *(.data*) *(.got*) }
  .bss : { *(.bss*) *(COMMON) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.eh_frame*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}
ASSERT(SIZEOF(.entry_read) > 4 && ADDR(.entry_read) + SIZEOF(.entry_read) <= 0x6f4b2c, "the entry leaves stock's sector read")
ASSERT(SIZEOF(.entry_write) > 4 && ADDR(.entry_write) + SIZEOF(.entry_write) <= 0x6f4910, "the write leaves stock's sector write")
ASSERT(ADDR(.body) + SIZEOF(.body) <= 0x719614, "the body leaves its retired extent")
ASSERT(SIZEOF(.interrupt) != 0 && ADDR(.interrupt) + SIZEOF(.interrupt) <= 0x719098, "the handler leaves its retired extent")
ASSERT(SIZEOF(.data) == 0 && SIZEOF(.bss) == 0, "the unit has writable statics")
ASSERT(SIZEOF(.compiler_builtins) == 0, "the unit links compiler-builtins")
