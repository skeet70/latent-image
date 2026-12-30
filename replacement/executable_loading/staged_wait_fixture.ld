ENTRY(xm1_staged_wait)
SECTIONS {
  .text 0x280000 : {
    __staged_fixture_start = .;
    *(.text*) *(.rodata*)
    . = ALIGN(4);
    __staged_fixture_end = .;
  }
  .bss 0x290000 (NOLOAD) : { __staged_fixture_bss_start = .; *(.bss*) *(COMMON) . = ALIGN(4); __staged_fixture_bss_end = .; }
  .data : { *(.data*) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.note*) *(.comment*) }
}
EXTERN(xm1_loading_delay) EXTERN(xm1_loading_wait_reserved) EXTERN(xm1_loading_send_message) EXTERN(xm1_loading_receive_message)
EXTERN(xm1_lower_read_clock_mask) EXTERN(xm1_lower_read_clock_restore) EXTERN(xm1_loading_mode) EXTERN(xm1_loading_current_task)
EXTERN(xm1_loading_sleep) EXTERN(xm1_loading_signal_reserved) EXTERN(xm1_loading_create_channel) EXTERN(xm1_loading_create_task)
ASSERT(SIZEOF(.data) == 0, "the fixture has initialized data")
