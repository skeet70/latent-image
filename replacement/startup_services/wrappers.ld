/* The message, handle and delay wrappers in the stock extents they replace. `[0x657300, 0x657384)` stays free for
   `start.ld`. */
ENTRY(xm1_message_send)

xm1_stock_error = 0x723398;
xm1_stock_log = 0x41a34;
xm1_stock_copy = 0x722054;
__aeabi_uidiv = 0x4d978;

MEMORY
{
  ALLOCATE (rx) : ORIGIN = 0x65722c, LENGTH = 0x657300 - 0x65722c
  FIND (rx) : ORIGIN = 0x657384, LENGTH = 0x65744c - 0x657384
  RELEASE (rx) : ORIGIN = 0x65744c, LENGTH = 0x6574b4 - 0x65744c
  DELAY (rx) : ORIGIN = 0x723ffc, LENGTH = 0x7240c8 - 0x723ffc
  SEND (rx) : ORIGIN = 0x72503c, LENGTH = 0x725214 - 0x72503c
  RECEIVE (rx) : ORIGIN = 0x725318, LENGTH = 0x725424 - 0x725318
}

SECTIONS
{
  .allocate : { KEEP(*(.text.xm1_handle_allocate)) *(.text.*5stock7delayed) } > ALLOCATE
  .find : { KEEP(*(.text.xm1_handle_find)) *(.text.*5stock6record) *(.text.*5stock6object) } > FIND
  .release : { KEEP(*(.text.xm1_handle_release)) } > RELEASE
  .delay : { KEEP(*(.text.xm1_delay)) } > DELAY
  .send : { KEEP(*(.text.xm1_message_send)) } > SEND
  .receive : { KEEP(*(.text.xm1_message_receive)) } > RECEIVE
  .rest : { *(.text .text.* .rodata .rodata.*) } > RELEASE
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > RELEASE
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(SIZEOF(.forbidden) == 0, "writable data")
ASSERT(xm1_handle_allocate == 0x65722c && xm1_handle_find == 0x657384 && xm1_handle_release == 0x65744c, "a handle entry moved")
ASSERT(xm1_delay == 0x723ffc && xm1_message_send == 0x72503c && xm1_message_receive == 0x725318, "an entry moved")
