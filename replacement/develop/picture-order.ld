/* For the suite alone. In an image the order is part of development. */
ENTRY(xm1_pipeline_image_order_picture)
xm1_pipeline_order_state = 0xe87ad4;
xm1_pipeline_order_set_conditions = 0xe804c0;
xm1_pipeline_order_start = 0xe843d4;
xm1_pipeline_order_failed = 0x139e000;
xm1_develop_enter_critical = 0x7235d8;
xm1_develop_leave_critical = 0x7236b0;
SECTIONS {
  .text 0xaca420 : { KEEP(*(.text.xm1_pipeline_image_order_picture)) *(.text*) *(.rodata*) }
  .entry 0xe85378 : { KEEP(*(.order_entry)) }
  .data : { *(.data*) *(.got*) }
  .bss : { *(.bss*) *(COMMON) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.eh_frame*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}
ASSERT(SIZEOF(.data) == 0 && SIZEOF(.bss) == 0, "the order has writable statics")
