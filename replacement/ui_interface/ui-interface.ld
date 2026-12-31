ENTRY(xm1_ui_frame_entry)
EXTERN(xm1_ui_receive xm1_ui_application_receive)

xm1_stock_frame_lock = 0x6d9478;
xm1_stock_frame_unlock = 0x6d9494;
xm1_stock_hand_off = 0x6d76ec;
xm1_stock_queue_presentation = 0x6cfc68;
xm1_stock_switch_rectangle = 0x6d0d78;
xm1_stock_send = 0x72503c;
xm1_stock_receive = 0x725318;
xm1_stock_sleep = 0x728c60;
xm1_stock_schedule_frame = 0x6dcb60;
xm1_stock_property = 0x61c93c;
xm1_stock_set_property = 0x61c91c;
xm1_stock_convert = 0x61d514;
xm1_stock_convert_failed = 0x89edc8;
xm1_stock_commit = 0xd4fc74;
xm1_stock_set_focus_column = 0x633fec;
xm1_stock_set_focus_row = 0x63400c;
xm1_stock_set_focus_size = 0x6341cc;
xm1_stock_battery = 0x6a0bb0;
xm1_stock_input_is_on = 0x6a0d00;

MEMORY {
  /* Stock's Wi-Fi code. */
  CODE (rx) : ORIGIN = 0x12a0000, LENGTH = 0x20000
  STATE (rw) : ORIGIN = 0x12c0000, LENGTH = 0x8000
}

SECTIONS
{
  .text : { *(.text*) *(.rodata*) . = ALIGN(4); } > CODE
  .data : { *(.data*) . = ALIGN(4); } > STATE
  .state (NOLOAD) : { *(.bss*) *(COMMON) . = ALIGN(4); } > STATE
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}
