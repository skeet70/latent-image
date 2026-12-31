/* The camera's clock over stock's bodies in `[0x69d2e8, 0x69da38)` and `[0x6b0e74, 0x6b21e0)`, and its state in stock's
   `[0x409c3498, 0x409c34cc)`, which core 0 names by the uncached address. */
ENTRY(xm1_calendar_task)

xm1_calendar_queue_create = 0x724cdc;
xm1_calendar_queue_delete = 0x724f08;
xm1_calendar_task_create = 0x725dd8;
xm1_calendar_task_delete = 0x72612c;
xm1_calendar_post = 0x72503c;
xm1_calendar_receive = 0x725318;
xm1_calendar_current_task = 0x723cb8;
xm1_calendar_timer_start = 0x69b328;
xm1_calendar_timer_cancel = 0x69b7a4;
xm1_calendar_enter_critical = 0x7235d8;
xm1_calendar_leave_critical = 0x7236b0;
xm1_calendar_chip_read = 0x6a5ce8;
xm1_calendar_chip_write = 0x6a5ed0;
xm1_calendar_shows_local = 0x6a7854;
xm1_calendar_difference = 0x6a7878;

MEMORY
{
  ENTRIES (rx) : ORIGIN = 0x69d2e8, LENGTH = 0x69da38 - 0x69d2e8
  SERVICE (rx) : ORIGIN = 0x6b0e74, LENGTH = 0x6b2014 - 0x6b0e74
  SHOWN_SECONDS (rx) : ORIGIN = 0x6b2014, LENGTH = 0x6b21e0 - 0x6b2014
  STATE (rw) : ORIGIN = 0x409c3498, LENGTH = 0x409c34cc - 0x409c3498
}

/* Functions fill the space between two entries. */
SECTIONS
{
  .entries : { KEEP(*(.text.entries)) } > ENTRIES
  .text 0x69d384 : { KEEP(*(.text.entry_text)) KEEP(*(.text.xm1_calendar_text .text.xm1_calendar_shown_text .text.xm1_calendar_home)) } > ENTRIES
  .shown_text 0x69d534 : { KEEP(*(.text.entry_shown_text)) KEEP(*(.text.xm1_calendar_pause .text.xm1_calendar_shut_down)) } > ENTRIES
  .seconds_text 0x69d56c : { KEEP(*(.text.entry_seconds_text)) KEEP(*(.text.xm1_calendar_seconds_text)) *(.text.*xm1_calendar*written*) } > ENTRIES
  .text_seconds 0x69d894 : { KEEP(*(.text.entry_text_seconds)) KEEP(*(.text.xm1_calendar_text_seconds)) } > ENTRIES
  .shown_seconds 0x6b2014 : { KEEP(*(.text.entry_shown_seconds)) KEEP(*(.text.xm1_calendar_shown_seconds .text.xm1_calendar_resume .text.xm1_calendar_local .text.xm1_calendar_shown)) } > SHOWN_SECONDS
  .service : { KEEP(*(.text.xm1_calendar_*)) *(.text .text.* .rodata .rodata.*) } > SERVICE
  .state (NOLOAD) : { *(.bss.*STATE*) } > STATE
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > SERVICE
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(xm1_calendar_entry_create == 0x69d2e8, "create moved")
ASSERT(xm1_calendar_entry_shown == 0x69d328, "the time shown moved")
ASSERT(xm1_calendar_entry_set == 0x69d358, "the setting moved")
ASSERT(xm1_calendar_entry_text == 0x69d384, "the text moved")
ASSERT(xm1_calendar_entry_shown_text == 0x69d534, "the text of the time shown moved")
ASSERT(xm1_calendar_entry_seconds_text == 0x69d56c, "the text of a count moved")
ASSERT(xm1_calendar_entry_text_seconds == 0x69d894, "the count of a text moved")
ASSERT(xm1_calendar_entry_shown_seconds == 0x6b2014, "the count of the time shown moved")
ASSERT(SIZEOF(.forbidden) == 0, "initialized or unplaced writable data")
