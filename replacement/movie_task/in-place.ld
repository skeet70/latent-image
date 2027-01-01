/* The file task over stock's, whose entries it keeps, and in four places of the sound code that //replacement/silent_sound
   retires. Stock's `0x11d8988`, which fills the thumbnail's request, its copy at `0x11d7ef8` with `0x11d7708`, the pause at
   `[0x11d8a88, 0x11d8b28)`, its header code below `0x11d752c` and everything from `0x11daa50` stay. */
ENTRY(xm1_movie_task_open)

xm1_stock_clean_cache = 0x42634;
xm1_stock_serial_open = 0x64a65c;
xm1_stock_serial_close = 0x64bd1c;
xm1_stock_serial_start = 0x64bf40;
xm1_stock_serial_stop = 0x64c1cc;
xm1_stock_serial_send = 0x64c4e0;
xm1_stock_serial_status = 0x64d29c;
xm1_stock_attach_interrupt = 0x64e918;
xm1_stock_detach_interrupt = 0x64eb20;
xm1_stock_engine_clock_on = 0x669a8c;
xm1_stock_engine_clock_off = 0x669b18;
xm1_stock_timer_start = 0x69b328;
xm1_stock_timer_cancel = 0x69b7a4;
xm1_stock_configuration = 0x69f8fc;
xm1_stock_configuration_half = 0x69fec8;
xm1_stock_file_time = 0x6b2014;
xm1_stock_machine_enter = 0x6e27ac;
xm1_stock_machine_leave = 0x6e2808;
xm1_stock_machine_post = 0x6e2b80;
xm1_stock_writer_clock = 0x6fae80;
xm1_stock_clip_name = 0x70fbfc;
xm1_stock_file_create = 0x71c648;
xm1_stock_file_write = 0x71c75c;
xm1_stock_file_close = 0x71c7bc;
xm1_stock_file_seek = 0x71c8d8;
xm1_stock_file_drop = 0x71c938;
xm1_stock_append_text = 0x721bac;
xm1_stock_mask = 0x7235d8;
xm1_stock_unmask = 0x7236b0;
xm1_stock_sleep = 0x723ce8;
xm1_stock_hold = 0x723ffc;
xm1_stock_convert_thumbnail = 0xd99138;
xm1_stock_space_for_clip = 0xed5d38;
xm1_stock_plan_header = 0x11cb3f8;
xm1_stock_write_header = 0x11cb4a0;
xm1_stock_11d42b4 = 0x11d42b4;
xm1_stock_begin_header = 0x11d60ac;
xm1_stock_date_header = 0x11d6de0;
xm1_stock_finish_header = 0x11d7154;
xm1_stock_copy_stream = 0x11d7ef8;
xm1_stock_code_thumbnail = 0x11daab8;
xm1_stock_name_tags = 0x11db370;
xm1_stock_divide = 0x4d978;
xm1_stock_divide_with_rest = 0x4da6c;
xm1_stock_copy = 0x89d908;
__aeabi_uidiv = xm1_stock_divide;
__aeabi_uidivmod = xm1_stock_divide_with_rest;
__aeabi_memcpy = xm1_stock_copy;
__aeabi_memcpy4 = xm1_stock_copy;
__aeabi_memcpy8 = xm1_stock_copy;

MEMORY
{
  OPEN (rx) : ORIGIN = 0x11d886c, LENGTH = 0x11d8900 - 0x11d886c
  FIRST (rx) : ORIGIN = 0x11d8900, LENGTH = 0x11d8938 - 0x11d8900
  START (rx) : ORIGIN = 0x11d8938, LENGTH = 0x11d8988 - 0x11d8938
  PICTURE (rx) : ORIGIN = 0x11d8a38, LENGTH = 0x11d8a88 - 0x11d8a38
  STOP (rx) : ORIGIN = 0x11d8b28, LENGTH = 0x11d8b78 - 0x11d8b28
  CLOSE (rx) : ORIGIN = 0x11d8b78, LENGTH = 0x11d8bcc - 0x11d8b78
  FRONT (rx) : ORIGIN = 0x11d7728, LENGTH = 0x11d7ef8 - 0x11d7728
  MIDDLE (rx) : ORIGIN = 0x11d8098, LENGTH = 0x11d886c - 0x11d8098
  SOUND_START (rx) : ORIGIN = 0x6e50b0, LENGTH = 0x6e6200 - 0x6e50b0
  SOUND_FRONT (rx) : ORIGIN = 0x6e6300, LENGTH = 0x6e7850 - 0x6e6300
  SOUND_BODY (rx) : ORIGIN = 0x6e7900, LENGTH = 0x6ea4cc - 0x6e7900
  SOUND_END (rwx) : ORIGIN = 0x6eb120, LENGTH = 0x6ec510 - 0x6eb120
  BODY (rx) : ORIGIN = 0x11d8bcc, LENGTH = 0x11daa50 - 0x11d8bcc
}

SECTIONS
{
  .open : { KEEP(*(.text.xm1_movie_task_open)) } > OPEN
  .first : { KEEP(*(.text.xm1_movie_task_first)) } > FIRST
  .start : { KEEP(*(.text.xm1_movie_task_start)) } > START
  .picture : { KEEP(*(.text.xm1_movie_task_picture)) } > PICTURE
  .stop : { KEEP(*(.text.xm1_movie_task_stop)) } > STOP
  .close : { KEEP(*(.text.xm1_movie_task_close)) } > CLOSE
  .front : { *(.text.*7devices6follow* .text.*7devices*Port* .text.*7devices*Devices*) } > FRONT
  .middle : { *(.text.*5sound* .text.*4clip* .text.*4card*) } > MIDDLE
  .sound_front : { *(.text.*13engine_notice* .text.*7picture* .text.*6engine*) } > SOUND_FRONT
  .ended : { KEEP(*(.data.ended)) } > SOUND_END
  .sound_end : { *(.text.*4tags* .text.*8messages7receive*) } > SOUND_END
  .sound_body : { *(.text.*4file*) } > SOUND_BODY
  .sound_body_data : { *(.rodata..L*) } > SOUND_BODY
  .body : { *(.text.*4taskINt*) } > BODY
  .sound_start : { *(.text .text.*) } > SOUND_START
  .sound_end_data : { *(.rodata .rodata.*) } > SOUND_END
  .state : ALIGN(8) { *(.data.state) } > SOUND_END
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > SOUND_END
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(xm1_movie_task_open == 0x11d886c, "open moved")
ASSERT(xm1_movie_task_first == 0x11d8900, "first moved")
ASSERT(xm1_movie_task_start == 0x11d8938, "start moved")
ASSERT(xm1_movie_task_picture == 0x11d8a38, "picture moved")
ASSERT(xm1_movie_task_stop == 0x11d8b28, "stop moved")
ASSERT(xm1_movie_task_close == 0x11d8b78, "close moved")
ASSERT(SIZEOF(.forbidden) == 0, "state that is not in the image")
ASSERT(xm1_movie_task_ended == 0x6eb120, "the words for the screen moved")
