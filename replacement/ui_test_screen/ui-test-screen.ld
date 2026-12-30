ENTRY(xm1_ui_frame_entry)
EXTERN(xm1_ui_key_entry xm1_ui_receive)

xm1_stock_frame_lock = 0x6d9478;
xm1_stock_frame_unlock = 0x6d9494;
xm1_stock_hand_off = 0x6d76ec;
xm1_stock_queue_presentation = 0x6cfc68;
xm1_stock_switch_rectangle = 0x6d0d78;
xm1_stock_send = 0x72503c;
xm1_stock_receive = 0x725318;
xm1_stock_sleep = 0x728c60;
xm1_stock_schedule_frame = 0x6dcb60;

MEMORY {
  /* Traps APP1b's property service leaves in its extent. */
  TRAPS (r) : ORIGIN = 0x624698, LENGTH = 0x62c120 - 0x624698
  /* Free in APP1b's bank. */
  BANK (rwx) : ORIGIN = 0xb29c00, LENGTH = 0xb357b0 - 0xb29c00
}

SECTIONS
{
  .faces : { *(.rodata.*_GLYPHS*) *(.rodata.*_COVERAGE*) . = ALIGN(4); } > TRAPS
  .text : { *(.text*) *(.rodata*) . = ALIGN(4); } > BANK
  .data : { *(.data*) } > BANK
  .state (NOLOAD) : { *(.bss*) *(COMMON) . = ALIGN(4); } > BANK
  ASSERT(SIZEOF(.data) == 0, "the unit has initialised state")
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}
