/* Loader B's kernel log and mailbox services in the stock extents they replace; the rest of each is the loaders' fill word. */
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
  .mailbox : {
    KEEP(*(.mailbox.send))
    . = 0xdad08; KEEP(*(.mailbox.receive))
    . = 0xdaf5c; KEEP(*(.mailbox.poll))
    . = 0xdb0a4; KEEP(*(.mailbox.timed_receive))
    . = 0xdb34c;
  } > mailbox =0xf000f0e7
  .mailbox_life : {
    KEEP(*(.mailbox.create))
    . = 0xdd618; KEEP(*(.mailbox.delete))
    . = 0xdd688;
  } > mailbox_life =0xf000f0e7
  .forbidden (NOLOAD) : { *(.data .data.* .bss .bss.* COMMON) } > log
  /DISCARD/ : { *(.ARM.exidx .ARM.exidx.* .ARM.extab .ARM.extab.* .comment .note .note.*) }
}

ASSERT(xm1_log_start == 0xd1354, "log start moved")
ASSERT(xm1_log_note == 0xd15a0, "log note moved")
ASSERT(xm1_log_exception == 0xd1668, "log exception moved")
ASSERT(xm1_mailbox_send == 0xdaa04, "mailbox send moved")
ASSERT(xm1_mailbox_receive == 0xdad08, "mailbox receive moved")
ASSERT(xm1_mailbox_poll == 0xdaf5c, "mailbox poll moved")
ASSERT(xm1_mailbox_timed_receive == 0xdb0a4, "mailbox timed_receive moved")
ASSERT(xm1_mailbox_create == 0xdd580, "mailbox create moved")
ASSERT(xm1_mailbox_delete == 0xdd618, "mailbox delete moved")
ASSERT(SIZEOF(.forbidden) == 0, "writable data present")
