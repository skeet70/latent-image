ENTRY(xm1_ui_frame_hook)
EXTERN(xm1_ui_receive xm1_ui_application_receive xm1_ui_receive_hook)

xm1_stock_frame_lock = 0x6d9478;
xm1_stock_frame_unlock = 0x6d9494;
xm1_stock_hand_off = 0x6d76ec;
xm1_stock_queue_presentation = 0x6cfc68;
xm1_stock_presented = 0x6d80f0;
xm1_stock_wait_notified = 0x7243a8;
xm1_stock_clear_notifications = 0x724638;
xm1_stock_switch_rectangle = 0x6d0d78;
xm1_stock_send = 0x72503c;
xm1_stock_receive = 0x725318;
xm1_stock_sleep = 0x728c60;
xm1_stock_schedule_frame = 0x6dcb60;
xm1_stock_property = 0x61c93c;
xm1_stock_set_property = 0x61c91c;
xm1_stock_use_focal_length = 0x63bc84;
xm1_stock_convert = 0x61d514;
xm1_stock_convert_failed = 0x89edc8;
xm1_stock_commit = 0xd4fc74;
xm1_stock_toggle_sunlight = 0xd13d60;
xm1_stock_send_live_record = 0xd466c8;
xm1_stock_publish_settings = 0xd15938;
xm1_stock_holds_keys = 0x949dd4;
xm1_stock_set_focus_column = 0x633fec;
xm1_stock_set_focus_row = 0x63400c;
xm1_stock_set_focus_size = 0x6341cc;
xm1_stock_set_event = 0x63270c;
xm1_stock_may_set_shutter = 0xd0f334;
xm1_stock_set_shutter = 0xd166c0;
xm1_stock_may_step_aperture = 0xd0ed54;
xm1_stock_step_aperture = 0xd16828;
xm1_stock_may_shift_program = 0xd0ebd8;
xm1_stock_shift_program = 0xd168b0;
xm1_stock_aperture = 0x9433a4;
xm1_stock_aperture_last = 0x9433f6;
xm1_stock_aperture_first = 0x9433f7;
xm1_stock_program_shift = 0x9568d0;
xm1_stock_menu_date = 0x954538;
xm1_stock_menu_time = 0x95453c;
xm1_stock_set_clock = 0xd46a1c;
xm1_stock_clock = 0x69d328;
xm1_stock_battery = 0x6a0bb0;
xm1_stock_input_is_on = 0x6a0d00;

MEMORY {
  /* Stock's Wi-Fi code. */
  CODE (rx) : ORIGIN = 0x12a0000, LENGTH = 0x20000
  CONSTANTS (r) : ORIGIN = 0x12c8000, LENGTH = 0x18000
  STATE (rw) : ORIGIN = 0x12c0000, LENGTH = 0x8000
  /* The end of the queue unit's bank, open from the start. */
  HOOK (rwx) : ORIGIN = 0xb17ff0, LENGTH = 16
}

SECTIONS
{
  .hook : { KEEP(*(.hook)) } > HOOK
  /* The stage looks for no addresses in this one. */
  .faces : { *(.rodata.*_GLYPHS*) *(.rodata.*_COVERAGE*) . = ALIGN(4); } > CONSTANTS
  .constants : { *(.rodata*) . = ALIGN(4); } > CONSTANTS
  .text : { *(.text*) . = ALIGN(4); } > CODE
  .data : { *(.data*) . = ALIGN(4); } > STATE
  .state (NOLOAD) : { *(.bss*) *(COMMON) . = ALIGN(4); } > STATE
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}
