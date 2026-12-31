/* Our handlers in the table of the recording task's machine at 0xe6bc28, and their code over the stock functions that
   only those handlers entered. Stock's `0xe737d4` between them has other callers and stays. */
ENTRY(xm1_movie_begin)

xm1_stock_set_priority = 0x723a14;
xm1_stock_this_task = 0x723cb8;
xm1_stock_post = 0x72503c;
xm1_stock_clear_picture_settings = 0x72d334;
xm1_stock_use_view = 0xe4e744;
xm1_stock_prepare_view = 0xe6da30;
xm1_stock_e6dff8 = 0xe6dff8;
xm1_stock_e6e014 = 0xe6e014;
xm1_stock_ask_view = 0xe719d4;
xm1_stock_ask_exposure = 0xe71a54;
xm1_stock_limit_was_reached = 0xe71b7c;
xm1_stock_all_is_marked = 0xe71ba8;
xm1_stock_forget_work = 0xe71c60;
xm1_stock_ask_for_pictures = 0xe71da8;
xm1_stock_is_first_picture = 0xe71ea4;
xm1_stock_is_empty = 0xe72164;
xm1_stock_request_rest = 0xe721e4;
xm1_stock_buffers_are_done = 0xe72218;
xm1_stock_request_empty = 0xe726a4;
xm1_stock_end_other_work = 0xe726bc;
xm1_stock_stop_view = 0xe7278c;
xm1_stock_was_last_picture = 0xe7283c;
xm1_stock_open_work = 0xe80e10;
xm1_stock_take_recording_post = 0xe8659c;
xm1_stock_frame_place = 0xe86c08;
xm1_stock_no_notice_text = 0xe86c1c;
xm1_stock_recording_task = 0xe86d30;
xm1_stock_selected_view = 0xe86dec;
xm1_stock_select_work = 0xe871c4;
xm1_stock_e87404 = 0xe87404;
xm1_stock_settings = 0xe87ad4;
xm1_stock_post_failed = 0xe87dd4;
xm1_stock_stop = 0xe881e8;
xm1_stock_set_ending = 0xe88220;
xm1_stock_watch_work = 0xe8897c;
xm1_stock_copy_message = 0xe88e1c;
xm1_stock_fill_tags = 0xeab384;
xm1_stock_no_notice = 0xeb0498;
xm1_stock_clear_marks = 0xeb0d1c;
xm1_stock_mark = 0xeb0ea0;
xm1_stock_release_buffer = 0xef97f4;
xm1_stock_11d5850 = 0x11d5850;
xm1_stock_writer_open = 0x11d886c;
xm1_stock_writer_start = 0x11d8938;
xm1_stock_writer_thumbnail = 0x11d8988;
xm1_stock_writer_code = 0x11d8a38;
xm1_stock_writer_stop = 0x11d8b28;
xm1_stock_writer_close = 0x11d8b78;
xm1_stock_clear_tags = 0x11db3bc;
xm1_stock_prepare_writer = 0x11dbe40;
__aeabi_uidiv = 0x4d978;
xm1_stock_divide_with_rest = 0x4da6c;
__aeabi_uidivmod = xm1_stock_divide_with_rest;
__aeabi_memcpy = 0x89d908;
__aeabi_memcpy4 = 0x89d908;
__aeabi_memcpy8 = 0x89d908;

MEMORY
{
  BEGIN (rx) : ORIGIN = 0xe66d00, LENGTH = 0xe66dac - 0xe66d00
  END (rx) : ORIGIN = 0xe672cc, LENGTH = 0xe67330 - 0xe672cc
  END_FROM_INSIDE (rx) : ORIGIN = 0xe67388, LENGTH = 0xe673e0 - 0xe67388
  ANSWER_CLOSED (rx) : ORIGIN = 0xe6ce98, LENGTH = 0xe6cef4 - 0xe6ce98
  ANSWER_STOPPED (rx) : ORIGIN = 0xe6cef4, LENGTH = 0xe6cf50 - 0xe6cef4
  ANSWER_CODED (rx) : ORIGIN = 0xe6cf50, LENGTH = 0xe6cfac - 0xe6cf50
  ANSWER_OPENED (rx) : ORIGIN = 0xe6cfac, LENGTH = 0xe6d008 - 0xe6cfac
  ANSWER_STARTED (rx) : ORIGIN = 0xe6d008, LENGTH = 0xe6d060 - 0xe6d008
  FRAMES (rx) : ORIGIN = 0xe72874, LENGTH = 0xe737d4 - 0xe72874
  STATUS (rx) : ORIGIN = 0xe737f8, LENGTH = 0xe739ac - 0xe737f8
  HANDLERS (rx) : ORIGIN = 0xe69f90, LENGTH = 0xe6a318 - 0xe69f90
  SETUP (rx) : ORIGIN = 0xe82854, LENGTH = 0xe83044 - 0xe82854
  REQUESTED (r) : ORIGIN = 0xe6bc2c, LENGTH = 4
  STATUS_THEN_PICTURES (r) : ORIGIN = 0xe6bc38, LENGTH = 4
  STATUS_THEN_STOP (r) : ORIGIN = 0xe6bc3c, LENGTH = 4
  ENDED (r) : ORIGIN = 0xe6bc48, LENGTH = 4
  VIEW_RUNS (r) : ORIGIN = 0xe6bc50, LENGTH = 4
  VIEW_RUNS_AT_THE_END (r) : ORIGIN = 0xe6bc54, LENGTH = 4
  ARRIVED (r) : ORIGIN = 0xe6bc58, LENGTH = 4
  ARRIVED_AT_THE_END (r) : ORIGIN = 0xe6bc5c, LENGTH = 4
  STARTED (r) : ORIGIN = 0xe6bc64, LENGTH = 4
  STARTED_AT_THE_END (r) : ORIGIN = 0xe6bc68, LENGTH = 4
  CODED (r) : ORIGIN = 0xe6bc6c, LENGTH = 4
  CODED_AT_THE_END (r) : ORIGIN = 0xe6bc70, LENGTH = 4
  REST_THEN_EMPTY (r) : ORIGIN = 0xe6bc74, LENGTH = 4
  STOPPED (r) : ORIGIN = 0xe6bc78, LENGTH = 4
  CLOSED (r) : ORIGIN = 0xe6bc7c, LENGTH = 4
  EMPTIED (r) : ORIGIN = 0xe6bc80, LENGTH = 4
  VIEW_HAS_STOPPED (r) : ORIGIN = 0xe6bc84, LENGTH = 4
  VIEW_IS_ASKED_TO_END (r) : ORIGIN = 0xe6bc88, LENGTH = 4
  LAST_VIEW (r) : ORIGIN = 0xe6bc8c, LENGTH = 4
  NUMBERED (r) : ORIGIN = 0xe6bc98, LENGTH = 4
  STATUS_THEN_REST (r) : ORIGIN = 0xe6bc9c, LENGTH = 4
}

SECTIONS
{
  .begin : { KEEP(*(.text.xm1_movie_begin)) } > BEGIN
  .end : { KEEP(*(.text.xm1_movie_end)) } > END
  .end_from_inside : { KEEP(*(.text.xm1_movie_end_from_inside)) } > END_FROM_INSIDE
  .answer_closed : { KEEP(*(.text.xm1_movie_answer_closed)) } > ANSWER_CLOSED
  .answer_stopped : { KEEP(*(.text.xm1_movie_answer_stopped)) } > ANSWER_STOPPED
  .answer_coded : { KEEP(*(.text.xm1_movie_answer_coded)) } > ANSWER_CODED
  .answer_opened : { KEEP(*(.text.xm1_movie_answer_opened)) } > ANSWER_OPENED
  .answer_started : { KEEP(*(.text.xm1_movie_answer_started)) } > ANSWER_STARTED
  .setup : { KEEP(*(.text.xm1_movie_machine_requested)) } > SETUP
  .handlers : { *(.text.*release_first .text.*take_status .text.*can_code .text.*release_waiting) } > HANDLERS
  .status : { *(.text.*stop_writer .text.*6ending3end .text.*notify) } > STATUS
  .frames : { *(.text .text.* .rodata .rodata.*) } > FRAMES
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > FRAMES
  .requested : { LONG(xm1_movie_machine_requested) } > REQUESTED
  .status_then_pictures : { LONG(xm1_movie_machine_status_then_pictures) } > STATUS_THEN_PICTURES
  .status_then_stop : { LONG(xm1_movie_machine_status_then_stop) } > STATUS_THEN_STOP
  .ended : { LONG(xm1_movie_machine_ended) } > ENDED
  .view_runs : { LONG(xm1_movie_machine_view_runs) } > VIEW_RUNS
  .view_runs_at_the_end : { LONG(xm1_movie_machine_view_runs_at_the_end) } > VIEW_RUNS_AT_THE_END
  .arrived : { LONG(xm1_movie_machine_arrived) } > ARRIVED
  .arrived_at_the_end : { LONG(xm1_movie_machine_arrived_at_the_end) } > ARRIVED_AT_THE_END
  .started : { LONG(xm1_movie_machine_started) } > STARTED
  .started_at_the_end : { LONG(xm1_movie_machine_started_at_the_end) } > STARTED_AT_THE_END
  .coded : { LONG(xm1_movie_machine_coded) } > CODED
  .coded_at_the_end : { LONG(xm1_movie_machine_coded_at_the_end) } > CODED_AT_THE_END
  .rest_then_empty : { LONG(xm1_movie_machine_rest_then_empty) } > REST_THEN_EMPTY
  .stopped : { LONG(xm1_movie_machine_stopped) } > STOPPED
  .closed : { LONG(xm1_movie_machine_closed) } > CLOSED
  .emptied : { LONG(xm1_movie_machine_emptied) } > EMPTIED
  .view_has_stopped : { LONG(xm1_movie_machine_view_has_stopped) } > VIEW_HAS_STOPPED
  .view_is_asked_to_end : { LONG(xm1_movie_machine_view_is_asked_to_end) } > VIEW_IS_ASKED_TO_END
  .last_view : { LONG(xm1_movie_machine_last_view) } > LAST_VIEW
  .numbered : { LONG(xm1_movie_machine_numbered) } > NUMBERED
  .status_then_rest : { LONG(xm1_movie_machine_status_then_rest) } > STATUS_THEN_REST
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(xm1_movie_begin == 0xe66d00, "begin moved")
ASSERT(xm1_movie_end == 0xe672cc, "end moved")
ASSERT(xm1_movie_end_from_inside == 0xe67388, "end_from_inside moved")
ASSERT(xm1_movie_answer_closed == 0xe6ce98, "answer_closed moved")
ASSERT(xm1_movie_answer_stopped == 0xe6cef4, "answer_stopped moved")
ASSERT(xm1_movie_answer_coded == 0xe6cf50, "answer_coded moved")
ASSERT(xm1_movie_answer_opened == 0xe6cfac, "answer_opened moved")
ASSERT(xm1_movie_answer_started == 0xe6d008, "answer_started moved")
ASSERT(SIZEOF(.forbidden) == 0, "writable data")
