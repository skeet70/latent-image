ENTRY(xm1_usb_start)
usb_clean_cache = 0x00042634;
usb_clock_request = 0x006499d0;
usb_interrupt_acquire = 0x0064e918;
usb_timer_start = 0x0069b328;
usb_critical_enter = 0x007235d8;
usb_critical_leave = 0x007236b0;
usb_wait_microseconds = 0x00723ffc;
usb_send = 0x0072503c;
usb_stock_dispatch = 0x00d80e98;
usb_file_open = 0x0071c648;
usb_file_position = 0x0071c8d8;
usb_file_read = 0x0071c6fc;
usb_file_close = 0x0071c7bc;
usb_file_delete = 0x0071c968;
usb_order = 0x00f2cb3c;
SECTIONS {
  /* The session, where CL1 closed stock's Wi-Fi. */
  .copy 0x012a0000 : { *(.text.*4copy*) *(.text.*3ptp*) *(.text.*4list*) *(.text.*9thumbnail*) *(.text.*4link*) *(.text.xm1_usb_dispatch) *(.text.*8usb_copy4look*) *(.text.*8usb_copy5serve*) }
  .copy_state 0x012a8000 : { *(.copy.state) *(.rodata.str*) }
  .copy_front 0x012a9000 : { *(.copy.front) }
  .dispatch 0x00d8124c : { KEEP(*(.text.usb_dispatch_call)) }
  .fault_word 0x0061c8c4 : { KEEP(*(.data.usb_fault_word)) }
  .cable_at_start 0x0073ae10 : { KEEP(*(.text.usb_cable_at_start)) }
  .reset 0x00d7b2bc : { KEEP(*(.text.usb_reset)) }
  .cable 0x00d7b98c : { KEEP(*(.text.usb_cable)) }
  .cable_after_standby 0x00ec812c : { KEEP(*(.text.usb_cable_after_standby)) }
  /* In the fixed bank, which the MPU opens to both cores. */
  .state 0x00f30828 : { *(.data*) *(.bss*) *(COMMON) *(.rodata*) }
  .helpers 0x00f2ad5c : { *(.text.*compiler_builtins*) *(.text.*11descriptors*) *(.text.*7control*) *(.text.*12xm1_usb_copy4tick) *(.text.*6Device*7connect*) }
  .body 0x00f3e6f0 : { *(.text*) }
  .symtab 0 : { *(.symtab) }
  .strtab 0 : { *(.strtab) }
  .shstrtab 0 : { *(.shstrtab) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.eh_frame*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}
ASSERT(SIZEOF(.fault_word) == 4 && SIZEOF(.reset) == 4 && SIZEOF(.dispatch) == 4 && SIZEOF(.cable) == 8 && SIZEOF(.cable_at_start) == 8 && SIZEOF(.cable_after_standby) == 4, "a changed place is missing")
ASSERT(ADDR(.state) + SIZEOF(.state) <= 0x00f32508 && ADDR(.helpers) + SIZEOF(.helpers) <= 0x00f2c940 && ADDR(.body) + SIZEOF(.body) <= 0x00f40f88, "the driver leaves its place")
ASSERT(SIZEOF(.copy) <= 0x8000 && SIZEOF(.copy_state) <= 0x1000 && SIZEOF(.copy_front) <= 0x15000, "the session leaves its place")
