/* Task 40 in stock's extent `[0x6d1b3c, 0x6d28a8)`. */
ENTRY(xm1_output_create)

xm1_stock_queue_create = 0x724cdc;
xm1_stock_queue_delete = 0x724f08;
xm1_stock_task_create = 0x725dd8;
xm1_stock_task_delete = 0x72612c;
xm1_stock_current_task = 0x723cb8;
xm1_stock_send = 0x72503c;
xm1_stock_receive = 0x725318;
xm1_stock_lock = 0x42574;
xm1_stock_unlock = 0x4257c;
xm1_stock_switch_clock = 0x649ab0;
xm1_stock_reply = 0x6dcb60;
xm1_stock_submit = 0x6c7318;
xm1_stock_commit = 0x6d16c8;
xm1_stock_switch_panel = 0x6d15d4;
xm1_stock_format = 0x6cf4e4;
xm1_stock_set_route = 0x6d1300;
xm1_stock_enable = 0x6d136c;
xm1_stock_set_last = 0x6d1134;
xm1_stock_set_scan = 0x6d1294;
memset = 0x742154;
memcpy = 0x722054;
__aeabi_memcpy = 0x722054;
__aeabi_memcpy4 = 0x722054;

MEMORY
{
  CODE (rx) : ORIGIN = 0x6d1b3c, LENGTH = 0x6d202c - 0x6d1b3c
  ENTRIES (rx) : ORIGIN = 0x6d202c, LENGTH = 0x6d23f4 - 0x6d202c
  DATA (rx) : ORIGIN = 0x6d23f4, LENGTH = 0x6d28a8 - 0x6d23f4
}

SECTIONS
{
  .entry_6d202c 0x6d202c : { LONG(0xea000000 | (((xm1_output_configure - 0x6d202c - 8) >> 2) & 0xffffff)) } > ENTRIES
  .entry_6d2088 0x6d2088 : { LONG(0xea000000 | (((xm1_output_choose - 0x6d2088 - 8) >> 2) & 0xffffff)) } > ENTRIES
  .entry_6d20a4 0x6d20a4 : { LONG(0xea000000 | (((xm1_output_renew - 0x6d20a4 - 8) >> 2) & 0xffffff)) } > ENTRIES
  .entry_6d20dc 0x6d20dc : { LONG(0xea000000 | (((xm1_output_mode - 0x6d20dc - 8) >> 2) & 0xffffff)) } > ENTRIES
  .entry_6d20fc 0x6d20fc : { LONG(0xea000000 | (((xm1_output_nothing - 0x6d20fc - 8) >> 2) & 0xffffff)) } > ENTRIES
  .entry_6d2230 0x6d2230 : { LONG(0xea000000 | (((xm1_output_create - 0x6d2230 - 8) >> 2) & 0xffffff)) } > ENTRIES
  .entry_6d22b8 0x6d22b8 : { LONG(0xea000000 | (((xm1_output_delete - 0x6d22b8 - 8) >> 2) & 0xffffff)) } > ENTRIES
  .entry_6d22f0 0x6d22f0 : { LONG(0xea000000 | (((xm1_output_switch - 0x6d22f0 - 8) >> 2) & 0xffffff)) } > ENTRIES
  .entry_6d23bc 0x6d23bc : { LONG(0xea000000 | (((xm1_output_reply - 0x6d23bc - 8) >> 2) & 0xffffff)) } > ENTRIES
  .entry_6d23f0 0x6d23f0 : { LONG(0xea000000 | (((xm1_output_commit - 0x6d23f0 - 8) >> 2) & 0xffffff)) } > ENTRIES
  .task : { *(.text.xm1_output_task .text.xm1_output_switch .text.xm1_output_commit .text.xm1_output_create .text.xm1_output_delete .text.xm1_output_reply) } > DATA
  .text : { *(.text .text.*) } > CODE
  .rodata : { *(.rodata .rodata.*) } > DATA
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > DATA
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(SIZEOF(.forbidden) == 0, "writable data")
