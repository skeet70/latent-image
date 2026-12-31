ENTRY(xm1_usb_start)
usb_clean_cache = 0x00042634;
usb_clock_request = 0x006499d0;
usb_interrupt_acquire = 0x0064e918;
usb_timer_start = 0x0069b328;
usb_critical_enter = 0x007235d8;
usb_critical_leave = 0x007236b0;
usb_wait_microseconds = 0x00723ffc;
SECTIONS {
  .fault_word 0x0061c8c4 : { KEEP(*(.data.usb_fault_word)) }
  .cable_at_start 0x0073ae10 : { KEEP(*(.text.usb_cable_at_start)) }
  .reset 0x00d7b2bc : { KEEP(*(.text.usb_reset)) }
  .cable 0x00d7b98c : { KEEP(*(.text.usb_cable)) }
  .cable_after_standby 0x00ec812c : { KEEP(*(.text.usb_cable_after_standby)) }
  /* In the fixed bank, which the MPU opens to both cores. */
  .state 0x00f30828 : { *(.data*) *(.bss*) *(COMMON) *(.rodata*) }
  .helpers 0x00f2ad5c : { *(.text.*compiler_builtins*) *(.text.*11descriptors*) *(.text.*7control*) }
  .body 0x00f3e6f0 : { *(.text*) }
  .symtab 0 : { *(.symtab) }
  .strtab 0 : { *(.strtab) }
  .shstrtab 0 : { *(.shstrtab) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.eh_frame*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}
ASSERT(SIZEOF(.fault_word) == 4 && SIZEOF(.reset) == 4 && SIZEOF(.cable) == 8 && SIZEOF(.cable_at_start) == 8 && SIZEOF(.cable_after_standby) == 4, "a changed place is missing")
ASSERT(ADDR(.state) + SIZEOF(.state) <= 0x00f32508 && ADDR(.helpers) + SIZEOF(.helpers) <= 0x00f2c940 && ADDR(.body) + SIZEOF(.body) <= 0x00f40f88, "USB1 leaves its place")
