/* Loader B's kernel log in the stock extents it replaces; the rest is the loaders' fill word. Nothing calls loader B's
   mailbox services, and its published table does not name them: those extents hold the fill word alone. */
ENTRY(xm1_log_start)

xm1_stock_current_task = 0xd118c;

MEMORY
{
  log (rx) : ORIGIN = 0xd1320, LENGTH = 0xd2420 - 0xd1320
  mailbox (rx) : ORIGIN = 0xdaa04, LENGTH = 0xdb34c - 0xdaa04
  mailbox_life (rx) : ORIGIN = 0xdd580, LENGTH = 0xdd688 - 0xdd580
}

SECTIONS
{
  .log : {
    . = 0xd1354; KEEP(*(.log.start))
    . = 0xd15a0; KEEP(*(.log.note))
    . = 0xd1668; KEEP(*(.log.exception))
    *(.text .text.* .rodata .rodata.*)
    . = 0xd2420;
  } > log =0xf000f0e7
  .mailbox : { LONG(0xe7f000f0) . = 0xdb34c; } > mailbox =0xf000f0e7
  .mailbox_life : { LONG(0xe7f000f0) . = 0xdd688; } > mailbox_life =0xf000f0e7
  .forbidden (NOLOAD) : { *(.data .data.* .bss .bss.* COMMON) } > log
  /DISCARD/ : { *(.ARM.exidx .ARM.exidx.* .ARM.extab .ARM.extab.* .comment .note .note.*) }
}

ASSERT(xm1_log_start == 0xd1354, "log start moved")
ASSERT(xm1_log_note == 0xd15a0, "log note moved")
ASSERT(xm1_log_exception == 0xd1668, "log exception moved")
ASSERT(SIZEOF(.forbidden) == 0, "writable data present")
