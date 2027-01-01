ENTRY(xm1_settings_receive)
EXTERN(xm1_settings_gate xm1_settings_switch_idle xm1_settings_after_request xm1_settings_commit xm1_settings_reset)

file_service_read_pages = 0x700cd8;
file_service_write_pages = 0x700d20;
file_service_current_task = 0x723cb8;
xm1_stock_post_media = 0x71fde4;
xm1_stock_attach = 0xec6790;
xm1_stock_send = 0x72503c;
xm1_stock_sleep = 0x728c60;
xm1_stock_timer = 0x69b328;
xm1_stock_input_event = 0x6334dc;
xm1_stock_set_outer = 0x6309c4;
xm1_stock_set = 0x624694;
xm1_stock_get = 0x61e110;
xm1_stock_load_record = 0x61d9ec;
xm1_stock_save_record = 0x61d8dc;
xm1_stock_building_live = 0x6379d8;
xm1_stock_build_live = 0x6434f8;
xm1_stock_copy_live = 0x63219c;
xm1_stock_send_live = 0x6396ec;
xm1_stock_restore_named = 0x61daa8;
xm1_stock_restore_previous = 0x61db18;
xm1_stock_commit = 0xd4fc74;
xm1_stock_reset = 0xd4e4d4;
/* The owned file service's, which the stage compares. */
xm1_stock_idle = 0xae0258;
/* Waits for an extent by its number. 3 is the last, `[0x11e0000, 0x144a5e0)`. */
xm1_stock_await_extent = 0x73b7a0;

MEMORY {
  /* Below the range that the start closes while it loads the extents (`0x73badc`). */
  SWITCHES (rx) : ORIGIN = 0xb17f80, LENGTH = 0x40
  /* Stock's Wi-Fi code. */
  CODE (rx) : ORIGIN = 0x12f0000, LENGTH = 0x8000
  /* The interface reads its first words at these addresses. */
  STATE (rw) : ORIGIN = 0x12f8000, LENGTH = 0x4000
  STORE_CODE (rx) : ORIGIN = 0x12fc000, LENGTH = 0x2000
  CONSTANTS (r) : ORIGIN = 0x12fe000, LENGTH = 0x2000
}

SECTIONS
{
  .switches : { KEEP(*(.switches)) } > SWITCHES
  .text.store : { *(.text.*xm1_settings_file5store* .text.*xm1_settings_file3raw*) . = ALIGN(4); } > STORE_CODE
  .text : { *(.text*) . = ALIGN(4); } > CODE
  .rodata : { *(.rodata*) . = ALIGN(4); } > CONSTANTS
  .sign (NOLOAD) : { KEEP(*(.bss.XM1_SETTINGS_NOT_KEPT)) KEEP(*(.bss.XM1_SETTINGS_BANK)) } > STATE
  .data : { *(.data*) . = ALIGN(4); } > STATE
  .state (NOLOAD) : { *(.bss*) *(COMMON) . = ALIGN(4); } > STATE
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}
ASSERT(ADDR(.sign) == 0x12f8000 && SIZEOF(.sign) == 0xe8, "the words for the interface have moved")
