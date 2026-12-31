/* Task 34 in stock's extents `[0x6d28a8, 0x6d3e64)` and `[0x6d3f38, 0x6d4834)`; the SPI writer between them is owned already. */
ENTRY(xm1_panel_create)

xm1_stock_queue_create = 0x724cdc;
xm1_stock_task_create = 0x725dd8;
xm1_stock_current_task = 0x723cb8;
xm1_stock_send = 0x72503c;
xm1_stock_receive = 0x725318;
xm1_stock_wait_flags = 0x7243a8;
xm1_stock_set_flags = 0x724558;
xm1_stock_set_priority = 0x723a14;
xm1_stock_submit = 0x64dc9c;
xm1_stock_configuration = 0x69f8fc;
xm1_stock_delay = 0x69b9c4;
xm1_stock_timer_start = 0x69b328;
xm1_stock_timer_cancel = 0x69b7a4;
xm1_stock_register_write = 0x6d3e64;
xm1_stock_light = 0x64e860;
xm1_stock_commit_plane = 0x6cfcac;
xm1_stock_television_on = 0x6ce860;
xm1_stock_television_off = 0x6ce84c;
xm1_stock_audio = 0x6e4c84;
memset = 0x742154;
memcpy = 0x722054;
__aeabi_memcpy = 0x722054;
__aeabi_memcpy4 = 0x722054;

MEMORY
{
  ENTRIES (rx) : ORIGIN = 0x6d28a8, LENGTH = 0x6d2fd4 - 0x6d28a8
  CODE (rx) : ORIGIN = 0x6d2fd4, LENGTH = 0x6d3e64 - 0x6d2fd4
  DATA (rx) : ORIGIN = 0x6d3f38, LENGTH = 0x6d4834 - 0x6d3f38
}

SECTIONS
{
  .entry_6d28a8 0x6d28a8 : { LONG(0xea000000 | (((xm1_panel_create - 0x6d28a8 - 8) >> 2) & 0xffffff)) } > ENTRIES
  .entry_6d293c 0x6d293c : { LONG(0xea000000 | (((xm1_panel_request - 0x6d293c - 8) >> 2) & 0xffffff)) } > ENTRIES
  .entry_6d29a0 0x6d29a0 : { LONG(0xe7f0def0) } > ENTRIES
  .entry_6d29bc 0x6d29bc : { LONG(0xea000000 | (((xm1_panel_set_source - 0x6d29bc - 8) >> 2) & 0xffffff)) } > ENTRIES
  .entry_6d29ec 0x6d29ec : { LONG(0xea000000 | (((xm1_panel_source - 0x6d29ec - 8) >> 2) & 0xffffff)) } > ENTRIES
  .entry_6d2a1c 0x6d2a1c : { LONG(0xea000000 | (((xm1_panel_set_channel - 0x6d2a1c - 8) >> 2) & 0xffffff)) } > ENTRIES
  .entry_6d2a7c 0x6d2a7c : { LONG(0xe7f0def0) } > ENTRIES
  .entry_6d2abc 0x6d2abc : { LONG(0xea000000 | (((xm1_panel_set_alternate - 0x6d2abc - 8) >> 2) & 0xffffff)) } > ENTRIES
  .entry_6d2ae8 0x6d2ae8 : { LONG(0xea000000 | (((xm1_panel_alternate - 0x6d2ae8 - 8) >> 2) & 0xffffff)) } > ENTRIES
  .entry_6d2b18 0x6d2b18 : { LONG(0xea000000 | (((xm1_panel_set_timing - 0x6d2b18 - 8) >> 2) & 0xffffff)) } > ENTRIES
  .entry_6d2b60 0x6d2b60 : { LONG(0xe7f0def0) } > ENTRIES
  .entry_6d2b90 0x6d2b90 : { LONG(0xea000000 | (((xm1_panel_set_enabled - 0x6d2b90 - 8) >> 2) & 0xffffff)) } > ENTRIES
  .entry_6d2bbc 0x6d2bbc : { LONG(0xea000000 | (((xm1_panel_enabled - 0x6d2bbc - 8) >> 2) & 0xffffff)) } > ENTRIES
  .entry_6d2bec 0x6d2bec : { LONG(0xea000000 | (((xm1_panel_configure - 0x6d2bec - 8) >> 2) & 0xffffff)) } > ENTRIES
  .entry_6d2c90 0x6d2c90 : { LONG(0xe7f0def0) } > ENTRIES
  .entry_6d2d20 0x6d2d20 : { LONG(0xe7f0def0) } > ENTRIES
  .entry_6d2d50 0x6d2d50 : { LONG(0xe7f0def0) } > ENTRIES
  .entry_6d2d80 0x6d2d80 : { LONG(0xea000000 | (((xm1_panel_set_second_flag - 0x6d2d80 - 8) >> 2) & 0xffffff)) } > ENTRIES
  .entry_6d2db0 0x6d2db0 : { LONG(0xe7f0def0) } > ENTRIES
  .entry_6d2de0 0x6d2de0 : { LONG(0xea000000 | (((xm1_panel_reset - 0x6d2de0 - 8) >> 2) & 0xffffff)) } > ENTRIES
  .entry_6d2df0 0x6d2df0 : { LONG(0xea000000 | (((xm1_stock_register_write - 0x6d2df0 - 8) >> 2) & 0xffffff)) } > ENTRIES
  .entry_6d2e00 0x6d2e00 : { LONG(0xea000000 | (((xm1_panel_accept - 0x6d2e00 - 8) >> 2) & 0xffffff)) } > ENTRIES
  .entry_6d2e10 0x6d2e10 : { LONG(0xea000000 | (((xm1_panel_accept - 0x6d2e10 - 8) >> 2) & 0xffffff)) } > ENTRIES
  .entry_6d2e24 0x6d2e24 : { LONG(0xea000000 | (((xm1_panel_output_class - 0x6d2e24 - 8) >> 2) & 0xffffff)) } > ENTRIES
  .entry_6d2eb4 0x6d2eb4 : { LONG(0xe7f0def0) } > ENTRIES
  .entry_6d2ee0 0x6d2ee0 : { LONG(0xea000000 | (((xm1_panel_hold_refresh - 0x6d2ee0 - 8) >> 2) & 0xffffff)) } > ENTRIES
  .entry_6d2f04 0x6d2f04 : { LONG(0xea000000 | (((xm1_panel_allow_refresh - 0x6d2f04 - 8) >> 2) & 0xffffff)) } > ENTRIES
  .entry_6d2f28 0x6d2f28 : { LONG(0xea000000 | (((xm1_panel_set_transition - 0x6d2f28 - 8) >> 2) & 0xffffff)) } > ENTRIES
  .entry_6d2f70 0x6d2f70 : { LONG(0xe7f0def0) } > ENTRIES
  .entry_6d2fa0 0x6d2fa0 : { LONG(0xe7f0def0) } > ENTRIES
  .entry_6d2fc0 0x6d2fc0 : { LONG(0xea000000 | (((xm1_panel_accept - 0x6d2fc0 - 8) >> 2) & 0xffffff)) } > ENTRIES
  .entry_6d2fd0 0x6d2fd0 : { LONG(0xea000000 | (((xm1_panel_accept - 0x6d2fd0 - 8) >> 2) & 0xffffff)) } > ENTRIES
  .settings : { *(.text.xm1_panel_configure .text.xm1_panel_create .text.xm1_panel_set_* .text.xm1_panel_output_class .text.xm1_panel_request .text.xm1_panel_accept) } > DATA
  .text : { *(.text .text.*) } > CODE
  .rodata : { *(.rodata .rodata.*) } > DATA
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > DATA
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(SIZEOF(.forbidden) == 0, "writable data")
