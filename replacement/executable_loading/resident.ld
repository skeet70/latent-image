ENTRY(xm1_loading_startup)
EXTERN(xm1_loading_startup)
EXTERN(xm1_loading_legacy_request)
EXTERN(xm1_loading_legacy_cancel)
EXTERN(xm1_loading_observe_completion)

PROVIDE(xm1_loading_create_channel = 0x724cdc);
PROVIDE(xm1_loading_create_task = 0x725dd8);
PROVIDE(xm1_loading_send_message = 0x72503c);
PROVIDE(xm1_loading_receive_message = 0x725318);
PROVIDE(xm1_loading_current_task = 0x723cb8);
PROVIDE(xm1_loading_wait_reserved = 0x724b68);
PROVIDE(xm1_loading_signal_reserved = 0x724c00);
PROVIDE(xm1_loading_action1 = 0x6aa5b4);
xm1_loading_action2 = 0x6aa5e4;
xm1_loading_section3 = 0x6aa6f8;
xm1_loading_selected = 0x6aa63c;
xm1_loading_region = 0x6aa750;
xm1_loading_initialize_storage = 0x69f920;
PROVIDE(xm1_loading_register_completion = 0x6c1444);
xm1_loading_release_task = 0x73b378;
PROVIDE(xm1_loading_sleep = 0x7240c8);
PROVIDE(xm1_loading_auxiliary = 0x6aa838);
PROVIDE(xm1_loading_mode = 0x657184);
xm1_loading_resident_image5 = 0x6a96c0;
xm1_loading_resident_plain = 0x6a9844;
PROVIDE(xm1_lower_read_clock_mask = 0x42560);
PROVIDE(xm1_lower_read_clock_restore = 0x42568);

MEMORY {
  INCLUDE fixed-memory.ld
}
PHDRS {
  code PT_LOAD FLAGS(5);
  data PT_LOAD FLAGS(6);
}
SECTIONS {
  .text 0xacaa00 : { __resident_body_start = .; *(.text*) *(.rodata*) } > OWNED_FIXED :code
  .data ALIGN(4) : { *(.data*) . = ALIGN(4); __resident_body_end = .; } > OWNED_FIXED :data
  .bss (NOLOAD) : { __resident_bss_start = .; *(.bss*) *(COMMON) . = ALIGN(4); __resident_bss_end = .; } > OWNED_FIXED :data
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.note*) *(.comment*) }
}
ASSERT(__resident_bss_end <= ORIGIN(OWNED_FIXED) + LENGTH(OWNED_FIXED), "resident loader exceeds reservation")
