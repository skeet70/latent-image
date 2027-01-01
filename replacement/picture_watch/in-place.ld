/* The picture watch in a piece of Root's retired code, and the two words of stock's that enter it. */
ENTRY(xm1_picture_watch_receive)

xm1_stock_receive = 0x725318;
xm1_stock_send = 0x72503c;
xm1_stock_send_notice = 0x72b680;
xm1_stock_current_task = 0x723cb8;
xm1_next_name_state = 0xf08f00;
xm1_picture_watch_restart_uncached = 0x40000000 + 0xf9c720;
xm1_picture_watch_busy_uncached = 0x40000000 + 0xf9c728;
xm1_picture_watch_unsaved_uncached = 0x40000000 + 0xf9c730;
xm1_picture_watch_saved_uncached = 0x40000000 + 0xf9c72c;
/* Zero for good, until //replacement/device_reset is linked with it. */
PROVIDE(xm1_lost_devices = 0xf9c724);

xm1_stock_notify_with_display = 0xdd6a74;
xm1_stock_request_number = 0xdce40c;
xm1_stock_ask_machine_3 = 0xde9ed0;
xm1_stock_mark_picture = 0xdd7a34;
xm1_stock_take_mark = 0xdd7af0;
xm1_stock_remember_saved = 0xdd8620;
xm1_stock_correct_count = 0xdd7854;
xm1_stock_ask_free_space = 0xdcceb8;
xm1_stock_store_free_space = 0xde9bc4;
xm1_stock_count_pictures_left = 0xdd01d4;
xm1_stock_ask_machine_53 = 0xdd97a0;
xm1_stock_ask_machine_48 = 0xdec664;
xm1_stock_ask_machine_30 = 0xdf2378;
xm1_stock_live_view_is_due = 0xdd95ec;
xm1_stock_review_flag = 0xdccb58;
xm1_stock_start_machine_0 = 0xde9504;
xm1_stock_is_in_first_four = 0xdcce7c;
xm1_stock_set_view_key = 0xdcce28;
xm1_stock_remember_event_number = 0xdd7bd4;
xm1_stock_choose_step = 0xdea390;
xm1_stock_repeat_notice = 0xdcb730;
xm1_stock_permit_development = 0xdd7bfc;
xm1_stock_remember_ending = 0xdd8770;
xm1_stock_outcome_of_waiting = 0xdd6e50;
xm1_stock_notify_end = 0xdd6d7c;
xm1_stock_close_series = 0xdd720c;
xm1_stock_clear_pictures = 0xdd8600;
xm1_stock_forget_request = 0xdce1f8;
xm1_stock_post_notice = 0xdcb6c0;
xm1_stock_refuse_request = 0xdcb764;
xm1_stock_forget_request_of = 0xdced58;
xm1_stock_store_request = 0xdcde04;
xm1_stock_reset_permission = 0xdd7254;
xm1_stock_clear_development = 0xdd7bb4;
xm1_stock_clear_events = 0xdd69b0;
xm1_stock_dd78b8 = 0xdd78b8;
xm1_stock_set_word_3d6c = 0xdcd4a8;
xm1_stock_df6a24 = 0xdf6a24;
xm1_stock_set_word_4e88 = 0xdd9694;
xm1_stock_copy_picture_settings = 0xdd8ef8;
xm1_stock_dcd314 = 0xdcd314;
xm1_stock_ask_half_press = 0xdf6598;
xm1_stock_count_picture = 0xdd7798;
xm1_stock_dcccc4 = 0xdcccc4;
xm1_stock_start_picture = 0xdd6e98;
xm1_stock_dccbb0 = 0xdccbb0;
xm1_stock_store_press_with_one = 0xdd6a40;
xm1_stock_dcbafc = 0xdcbafc;
xm1_stock_dd93a4 = 0xdd93a4;
xm1_stock_dd8728 = 0xdd8728;
xm1_stock_dd86a4 = 0xdd86a4;
xm1_stock_dd74e0 = 0xdd74e0;
xm1_stock_choose_permit_mode = 0xdd7c64;
xm1_stock_dea0f0 = 0xdea0f0;
xm1_stock_display_answer = 0xdeaafc;
xm1_stock_ask_stabilizer = 0xdec9d4;
xm1_stock_ask_display = 0xdeab48;
xm1_stock_dd9534 = 0xdd9534;
xm1_stock_df10a0 = 0xdf10a0;
xm1_stock_select_display_mode = 0xdd0698;
xm1_stock_set_display_timing = 0xde9d08;
xm1_stock_ded4a0 = 0xded4a0;
xm1_stock_dd721c = 0xdd721c;
xm1_stock_dcfcc4 = 0xdcfcc4;
xm1_stock_dea4e8 = 0xdea4e8;
xm1_stock_dd94dc = 0xdd94dc;


MEMORY
{
  RECEIVE_CALL (rx) : ORIGIN = 0xe00aac, LENGTH = 4
  NOTICE_ENTRY (rx) : ORIGIN = 0xdcb6c0, LENGTH = 4
  NOTHING (r) : ORIGIN = 0xe3bf34, LENGTH = 4
  EXPOSURE_BEGAN (r) : ORIGIN = 0xe3bf8c, LENGTH = 4
  ACCEPTED (r) : ORIGIN = 0xe3bf90, LENGTH = 4
  CAN_BE_SHOWN (r) : ORIGIN = 0xe3bfec, LENGTH = 4
  STEP_19 (r) : ORIGIN = 0xe3bffc, LENGTH = 4
  DEVELOPED (r) : ORIGIN = 0xe3c004, LENGTH = 4
  SAVED (r) : ORIGIN = 0xe3c024, LENGTH = 4
  FREE_SPACE (r) : ORIGIN = 0xe3c02c, LENGTH = 4
  NEXT_DEVELOPMENT (r) : ORIGIN = 0xe3bfd0, LENGTH = 4
  RAW_ENDED (r) : ORIGIN = 0xe3bfdc, LENGTH = 4
  END (r) : ORIGIN = 0xe3c058, LENGTH = 4
  WHILE_EXPOSING (r) : ORIGIN = 0xe3c084, LENGTH = 4
  REQUESTED (r) : ORIGIN = 0xe3bf44, LENGTH = 4
  RAW_FRAME (r) : ORIGIN = 0xe3bfa8, LENGTH = 4
  LIVE_VIEW (r) : ORIGIN = 0xe3c0a4, LENGTH = 4
  WAITING (r) : ORIGIN = 0xe3bf40, LENGTH = 4
  NEXT_DEVELOPMENT_WITH_LIVE_VIEW (r) : ORIGIN = 0xe3bfd4, LENGTH = 4
  CAN_BE_SHOWN_WITH_LIVE_VIEW (r) : ORIGIN = 0xe3bff8, LENGTH = 4
  DEVELOPED_WITH_LIVE_VIEW (r) : ORIGIN = 0xe3c010, LENGTH = 4
  SAVED_WITH_LIVE_VIEW (r) : ORIGIN = 0xe3c028, LENGTH = 4
  END_AFTER_FREE_SPACE (r) : ORIGIN = 0xe3c030, LENGTH = 4
  MACHINE_3_WITH_LIVE_VIEW (r) : ORIGIN = 0xe3c0a8, LENGTH = 4
  END_AFTER_MACHINE_3 (r) : ORIGIN = 0xe3c0ac, LENGTH = 4
  REQUESTED_WHILE_SAVING (r) : ORIGIN = 0xe3bf4c, LENGTH = 4
  REQUESTED_BEFORE_THE_END (r) : ORIGIN = 0xe3bf50, LENGTH = 4
  SAVED_WHILE_EXPOSING (r) : ORIGIN = 0xe3c014, LENGTH = 4
  SAVED_AFTER_THE_RAW_FRAME (r) : ORIGIN = 0xe3c018, LENGTH = 4
  EARLIER_ENDED (r) : ORIGIN = 0xe3c060, LENGTH = 4
  EARLIER_ENDED_WITH_LIVE_VIEW (r) : ORIGIN = 0xe3c06c, LENGTH = 4
  /* Stock's longest handlers, which nothing enters any more. */
  OLD_REQUESTED_WHILE_SAVING (rx) : ORIGIN = 0xe139b0, LENGTH = 0xe14268 - 0xe139b0
  OLD_SAVED_EARLIER (rx) : ORIGIN = 0xe17c58, LENGTH = 0xe17f70 - 0xe17c58
  OLD_END (rx) : ORIGIN = 0xe195a0, LENGTH = 0xe198b4 - 0xe195a0
  OLD_REQUESTED (rx) : ORIGIN = 0xe1357c, LENGTH = 0xe1399c - 0xe1357c
  OLD_NEXT_DEVELOPMENT (rx) : ORIGIN = 0xe16d34, LENGTH = 0xe171ec - 0xe16d34
  OLD_RAW_FRAME (rx) : ORIGIN = 0xe1557c, LENGTH = 0xe15a3c - 0xe1557c
  OLD_LIVE_VIEW (rx) : ORIGIN = 0xe1b410, LENGTH = 0xe1bac4 - 0xe1b410
  PIECE (rwx) : ORIGIN = 0xf99ad0, LENGTH = 0xf9c720 - 0xf99ad0
  RESTART (rw) : ORIGIN = 0xf9c720, LENGTH = 0xf9c740 - 0xf9c720
}

SECTIONS
{
  .receive_call : { LONG(0xeb000000 | (((xm1_picture_watch_receive - 0xe00aac - 8) >> 2) & 0xffffff)) } > RECEIVE_CALL
  .notice_entry : { LONG(0xea000000 | (((xm1_picture_watch_notice - 0xdcb6c0 - 8) >> 2) & 0xffffff)) } > NOTICE_ENTRY
  .nothing : { LONG(xm1_picture_machine_nothing) } > NOTHING
  .exposure_began : { LONG(xm1_picture_machine_exposure_began) } > EXPOSURE_BEGAN
  .accepted : { LONG(xm1_picture_machine_accepted) } > ACCEPTED
  .can_be_shown : { LONG(xm1_picture_machine_can_be_shown) } > CAN_BE_SHOWN
  .step_19 : { LONG(xm1_picture_machine_step_19) } > STEP_19
  .developed : { LONG(xm1_picture_machine_developed) } > DEVELOPED
  .saved : { LONG(xm1_picture_machine_saved) } > SAVED
  .free_space : { LONG(xm1_picture_machine_free_space) } > FREE_SPACE
  .next_development : { LONG(xm1_picture_machine_next_development) } > NEXT_DEVELOPMENT
  .raw_ended : { LONG(xm1_picture_machine_raw_ended) } > RAW_ENDED
  .end : { LONG(xm1_picture_machine_end) } > END
  .while_exposing : { LONG(xm1_picture_machine_while_exposing) } > WHILE_EXPOSING
  .requested : { LONG(xm1_picture_machine_requested) } > REQUESTED
  .raw_frame : { LONG(xm1_picture_machine_raw_frame) } > RAW_FRAME
  .live_view : { LONG(xm1_picture_machine_live_view) } > LIVE_VIEW
  .waiting : { LONG(xm1_picture_machine_waiting) } > WAITING
  .next_development_with_live_view : { LONG(xm1_picture_machine_next_development_with_live_view) } > NEXT_DEVELOPMENT_WITH_LIVE_VIEW
  .can_be_shown_with_live_view : { LONG(xm1_picture_machine_can_be_shown_with_live_view) } > CAN_BE_SHOWN_WITH_LIVE_VIEW
  .developed_with_live_view : { LONG(xm1_picture_machine_developed_with_live_view) } > DEVELOPED_WITH_LIVE_VIEW
  .saved_with_live_view : { LONG(xm1_picture_machine_saved_with_live_view) } > SAVED_WITH_LIVE_VIEW
  .end_after_free_space : { LONG(xm1_picture_machine_end_after_free_space) } > END_AFTER_FREE_SPACE
  .machine_3_with_live_view : { LONG(xm1_picture_machine_machine_3_with_live_view) } > MACHINE_3_WITH_LIVE_VIEW
  .end_after_machine_3 : { LONG(xm1_picture_machine_end_after_machine_3) } > END_AFTER_MACHINE_3
  .requested_while_saving : { LONG(xm1_picture_machine_requested_while_saving) } > REQUESTED_WHILE_SAVING
  .requested_before_the_end : { LONG(xm1_picture_machine_requested_before_the_end) } > REQUESTED_BEFORE_THE_END
  .saved_while_exposing : { LONG(xm1_picture_machine_saved_while_exposing) } > SAVED_WHILE_EXPOSING
  .saved_after_the_raw_frame : { LONG(xm1_picture_machine_saved_after_the_raw_frame) } > SAVED_AFTER_THE_RAW_FRAME
  .earlier_ended : { LONG(xm1_picture_machine_earlier_ended) } > EARLIER_ENDED
  .earlier_ended_with_live_view : { LONG(xm1_picture_machine_earlier_ended_with_live_view) } > EARLIER_ENDED_WITH_LIVE_VIEW
  .text.old_requested : { KEEP(*(.text.xm1_picture_machine_requested .text.xm1_picture_machine_while_exposing)) *(.text.*7picture*5Phase8deadline*) *(.text.*7picture*8Sequence14open_next_file*) *(.text.*7picture*8Sequence6admits*) } > OLD_REQUESTED
  .text.old_raw_frame : { KEEP(*(.text.xm1_picture_machine_raw_frame .text.xm1_picture_machine_raw_ended)) *(.text.*7picture*8Sequence6settle*) *(.text.*7picture*5Phase7outcome*) } > OLD_RAW_FRAME
  .text.old_next_development : { KEEP(*(.text.xm1_picture_machine_next_development .text.xm1_picture_machine_next_development_with_live_view .text.xm1_picture_machine_end_after_machine_3)) *(.text.*6taking5begin*) *(.text.*7picture*8Sequence18live_view_may_wait*) } > OLD_NEXT_DEVELOPMENT
  .text.old_live_view : { KEEP(*(.text.xm1_picture_machine_live_view .text.xm1_picture_machine_end .text.xm1_picture_machine_end_after_free_space)) *(.text.*7closing6permit*) *(.text.*3mem6memcpy*) } > OLD_LIVE_VIEW
  .text.old_requested_while_saving : { KEEP(*(.text.xm1_picture_machine_*)) *(.text.*xm1_picture_machine*) } > OLD_REQUESTED_WHILE_SAVING
  .text.old_end : { KEEP(*(.text.xm1_picture_watch_notice)) *(.text.*7picture*8Sequence6remove*) } > OLD_END
  .text.old_saved_earlier : { *(.text.*xm1_picture_watch7closing*) *(.text.*5Watch12has_no_place*) } > OLD_SAVED_EARLIER
  .text : { KEEP(*(.text.xm1_picture_watch_receive)) *(.text .text.*) *(.rodata .rodata.*) } > PIECE
  .data : { *(.data .data.*) } > PIECE
  .restart : { FILL(0) . += 32; } > RESTART
  .forbidden : { *(.bss .bss.* COMMON .got .got.*) } > PIECE
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(SIZEOF(.forbidden) == 0, "state without its first values")
ASSERT(SIZEOF(.data) <= 768, "more state than the piece was given for")
