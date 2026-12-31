/* Loader A's kernel log and mailbox services in the stock extents they replace; the rest of each is the loaders' fill word. */
ENTRY(xm1_log_start)

xm1_stock_current_task = 0x4118c;

MEMORY
{
  log (rx) : ORIGIN = 0x41320, LENGTH = 0x42420 - 0x41320
  mailbox (rx) : ORIGIN = 0x4aa44, LENGTH = 0x4b38c - 0x4aa44
  mailbox_life (rx) : ORIGIN = 0x4d5bc, LENGTH = 0x4d6c4 - 0x4d5bc
}

SECTIONS
{
  .log : {
    . = 0x41354; KEEP(*(.log.start))
    . = 0x41548; KEEP(*(.log.set_hook))
    . = 0x415a0; KEEP(*(.log.note))
    . = 0x41668; KEEP(*(.log.exception))
    *(.text .text.* .rodata .rodata.*)
    . = 0x41a34; KEEP(*(.log.report))
    . = 0x41c8c; KEEP(*(.log.trace))
    . = 0x41f70; KEEP(*(.log.text))
    . = 0x4208c; KEEP(*(.log.pair))
    . = 0x42188; KEEP(*(.log.name))
    . = 0x422d8; KEEP(*(.log.other_pair))
    . = 0x423d4; KEEP(*(.log.copy))
    . = 0x423f4; KEEP(*(.log.enable))
    . = 0x42420;
  } > log =0xf000f0e7
  .mailbox : {
    KEEP(*(.mailbox.send))
    . = 0x4ad48; KEEP(*(.mailbox.receive))
    . = 0x4af9c; KEEP(*(.mailbox.poll))
    . = 0x4b0e4; KEEP(*(.mailbox.timed_receive))
    . = 0x4b38c;
  } > mailbox =0xf000f0e7
  .mailbox_life : {
    KEEP(*(.mailbox.create))
    . = 0x4d654; KEEP(*(.mailbox.delete))
    . = 0x4d6c4;
  } > mailbox_life =0xf000f0e7
  .forbidden (NOLOAD) : { *(.data .data.* .bss .bss.* COMMON) } > log
  /DISCARD/ : { *(.ARM.exidx .ARM.exidx.* .ARM.extab .ARM.extab.* .comment .note .note.*) }
}

ASSERT(xm1_log_start == 0x41354, "log start moved")
ASSERT(xm1_log_set_hook == 0x41548, "log set_hook moved")
ASSERT(xm1_log_note == 0x415a0, "log note moved")
ASSERT(xm1_log_exception == 0x41668, "log exception moved")
ASSERT(xm1_log_report == 0x41a34, "log report moved")
ASSERT(xm1_log_trace == 0x41c8c, "log trace moved")
ASSERT(xm1_log_text == 0x41f70, "log text moved")
ASSERT(xm1_log_pair == 0x4208c, "log pair moved")
ASSERT(xm1_log_name == 0x42188, "log name moved")
ASSERT(xm1_log_other_pair == 0x422d8, "log other_pair moved")
ASSERT(xm1_log_copy == 0x423d4, "log copy moved")
ASSERT(xm1_log_enable == 0x423f4, "log enable moved")
ASSERT(xm1_mailbox_send == 0x4aa44, "mailbox send moved")
ASSERT(xm1_mailbox_receive == 0x4ad48, "mailbox receive moved")
ASSERT(xm1_mailbox_poll == 0x4af9c, "mailbox poll moved")
ASSERT(xm1_mailbox_timed_receive == 0x4b0e4, "mailbox timed_receive moved")
ASSERT(xm1_mailbox_create == 0x4d5bc, "mailbox create moved")
ASSERT(xm1_mailbox_delete == 0x4d654, "mailbox delete moved")
ASSERT(SIZEOF(.forbidden) == 0, "writable data present")
