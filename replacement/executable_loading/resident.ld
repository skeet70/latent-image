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
PROVIDE(xm1_loading_lookup_resource = 0x657114);
PROVIDE(xm1_loading_read_indexed = 0x6a8ff0);
PROVIDE(xm1_loading_read_resource = 0x6a8f1c);
PROVIDE(xm1_loading_read_adjustment = 0x6a9c70);
PROVIDE(xm1_loading_read_template = 0x6a9ac4);
PROVIDE(xm1_loading_read_profile_blocks = 0x6a8e84);
PROVIDE(xm1_loading_wait_calibration_scratch = 0x724b68);
PROVIDE(xm1_loading_signal_calibration_scratch = 0x724c00);
xm1_loading_release_task = 0x73b378;
PROVIDE(xm1_loading_sleep = 0x7240c8);
PROVIDE(xm1_loading_delay = 0x723ce8);
PROVIDE(xm1_loading_mode = 0x657184);
xm1_loading_resident_image5 = 0x6a96c0;
xm1_loading_resident_plain = 0x6a9844;
PROVIDE(xm1_lower_read_clock_mask = 0x42560);
PROVIDE(xm1_lower_read_clock_restore = 0x42568);
PROVIDE(xm1_power_semaphore_wait = 0x724b68);
PROVIDE(xm1_power_semaphore_signal = 0x724c00);
PROVIDE(xm1_power_resource_route_request = 0x6499d0);
PROVIDE(xm1_lower_read_clean_invalidate = 0x42634);

MEMORY {
  INCLUDE fixed-memory.ld
}
PHDRS {
  code PT_LOAD FLAGS(5);
  data PT_LOAD FLAGS(6);
}
SECTIONS {
  .text 0xacaa00 : {
    __resident_body_start = .;
    *(.text*)
    KEEP(*(.rodata.resident_indexed_profile))
    *(.rodata*)
  } > OWNED_FIXED :code
  .data ALIGN(4) : { *(.data*) . = ALIGN(4); __resident_body_end = .; } > OWNED_FIXED :data
  .bss (NOLOAD) : {
    __resident_bss_start = .;
    . = ALIGN(32);
    __resident_boundary_receipt_start = .;
    . += DEFINED(XM1_RESIDENT_CALIBRATION_PROFILE) ? 1312 : (DEFINED(XM1_RESIDENT_INDEXED_PROFILE) ? 544 : 384);
    __resident_boundary_receipt_end = .;
    *(.bss*) *(COMMON)
    . = ALIGN(4);
    __resident_bss_end = .;
  } > OWNED_FIXED :data
  xm1_resident_boundary_receipt_uncached = ABSOLUTE(__resident_boundary_receipt_start + 0x40000000);
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.note*) *(.comment*) }
}
ASSERT(__resident_bss_end <= ORIGIN(OWNED_FIXED) + LENGTH(OWNED_FIXED), "resident loader exceeds reservation")
