/* The picture watch in a piece of Root's retired code, and the two words of stock's that enter it. */
ENTRY(xm1_picture_watch_receive)

xm1_stock_receive = 0x725318;
xm1_stock_send = 0x72503c;
xm1_stock_send_notice = 0x72b680;
xm1_stock_current_task = 0x723cb8;
xm1_next_name_state = 0xf08f00;
xm1_picture_watch_restart_uncached = 0x40000000 + 0xf9c720;
/* Zero for good, until //replacement/device_reset is linked with it. */
PROVIDE(xm1_lost_devices = 0xf9c724);

MEMORY
{
  RECEIVE_CALL (rx) : ORIGIN = 0xe00aac, LENGTH = 4
  NOTICE_ENTRY (rx) : ORIGIN = 0xdcb6c0, LENGTH = 4
  PIECE (rwx) : ORIGIN = 0xf99ad0, LENGTH = 0xf9c720 - 0xf99ad0
  RESTART (rw) : ORIGIN = 0xf9c720, LENGTH = 0xf9c740 - 0xf9c720
}

SECTIONS
{
  .receive_call : { LONG(0xeb000000 | (((xm1_picture_watch_receive - 0xe00aac - 8) >> 2) & 0xffffff)) } > RECEIVE_CALL
  .notice_entry : { LONG(0xea000000 | (((xm1_picture_watch_notice - 0xdcb6c0 - 8) >> 2) & 0xffffff)) } > NOTICE_ENTRY
  .text : { KEEP(*(.text.xm1_picture_watch_receive)) KEEP(*(.text.xm1_picture_watch_notice)) *(.text .text.*) *(.rodata .rodata.*) } > PIECE
  .data : { *(.data .data.*) } > PIECE
  .restart : { FILL(0) . += 32; } > RESTART
  .forbidden : { *(.bss .bss.* COMMON .got .got.*) } > PIECE
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(SIZEOF(.forbidden) == 0, "state without its first values")
ASSERT(SIZEOF(.data) <= 256, "more state than the piece was given for")
