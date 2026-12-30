ENTRY(xm1_pipeline_image_order_picture)
xm1_pipeline_order_state = 0xe87ad4;
xm1_pipeline_order_set_conditions = 0xe804c0;
xm1_pipeline_order_start = 0xe843d4;
SECTIONS {
  .text 0xe85378 : { KEEP(*(.text.xm1_pipeline_image_order_picture)) *(.text*) *(.rodata*) }
  .data : { *(.data*) *(.got*) }
  .bss : { *(.bss*) *(COMMON) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.eh_frame*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}
ASSERT(ADDR(.text) + SIZEOF(.text) <= 0xe85a4c, "the order leaves stock's extent")
ASSERT(SIZEOF(.data) == 0 && SIZEOF(.bss) == 0, "the order has writable statics")
