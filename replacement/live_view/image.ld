/* Task 48's live view, half press and shot in the range that closed stock code left, behind a branch at each of stock's entries. */
ENTRY(xm1_live_first_field)

xm1_stock_enter_critical = 0x7235d8;
xm1_stock_leave_critical = 0x7236b0;
xm1_stock_current_task = 0x723cb8;
xm1_stock_send = 0x72503c;
xm1_stock_sensor_mode = 0xedb590;
xm1_stock_mode_is_extended = 0xef6884;
xm1_stock_mode_overlaps = 0xef663c;
xm1_stock_get_readout = 0xed8b10;
xm1_stock_set_readout = 0xed8b6c;
xm1_stock_stamp_readout = 0xedb51c;
xm1_stock_get_exposure = 0xed8af4;
xm1_stock_set_exposure = 0xed8b2c;
xm1_stock_set_targets = 0xed9378;
xm1_stock_zoom_index = 0x76d9c8;
xm1_stock_focus_position = 0x76da84;
xm1_stock_place = 0xeeb888;
xm1_stock_hide_picture = 0xeeb75c;
xm1_stock_flush_display = 0xeeb5b4;
xm1_stock_start_readout = 0x102e2a4;
xm1_stock_start_display_signals = 0xeeb7c0;
xm1_stock_reduce = 0x10547b8;
xm1_stock_change_area = 0x102de7c;
xm1_stock_change_configuration = 0x102a12c;
xm1_stock_start_contrast = 0x10321dc;
xm1_stock_follow_focus_window = 0x1036ba4;
xm1_stock_count_process = 0x103eb78;
xm1_stock_run_process = 0x103d23c;
xm1_stock_feed_second_output = 0x10307d0;
xm1_stock_start_focus_window = 0x1035aa0;
xm1_stock_draw_overlay = 0x103743c;
xm1_stock_step_scaler = 0x1035f6c;
xm1_stock_search_faces = 0x1030ed4;
xm1_stock_place_movie_picture = 0x102cae4;
xm1_stock_reduce_movie_frame = 0x1031664;
xm1_stock_tell_movie_zoom = 0x740b18;
xm1_stock_stop_display_signals = 0xeeb83c;
xm1_stock_attach_field = 0x7411c4;
xm1_stock_detach_field = 0x74140c;
xm1_stock_configuration_byte = 0x69f8fc;
xm1_stock_start_wide_pair = 0xed95cc;
xm1_stock_start_pair = 0xed9040;
xm1_stock_stop_pair = 0xed9514;
xm1_stock_start_shot_pair = 0xed9af0;
xm1_stock_stop_shot_pair_after_frame = 0xed9edc;
xm1_stock_set_selection = 0xed8bac;
xm1_stock_balance = 0xef4b1c;
xm1_stock_switch_extra_target = 0xef320c;
xm1_stock_begin_press_transfers = 0xed98d4;
xm1_stock_start_movie_press_readout = 0x102e978;
xm1_stock_aim_movie_sensor = 0x102eeb4;
xm1_stock_turn_movie_frames = 0x1040ee0;
xm1_stock_turn_movie_display = 0x104147c;
xm1_stock_show_movie = 0x1041608;
xm1_stock_place_movie_press = 0x102fe34;
xm1_stock_rest_movie_press = 0x1030008;
xm1_stock_stop_movie_press = 0x102ffb0;
xm1_stock_prepare_focus_copies = 0x1042de0;
xm1_stock_shape_focus_copies = 0x10430f8;
xm1_stock_filled_frame = 0x1042c9c;
xm1_stock_copy_for_focus = 0x1042f28;
xm1_stock_end_focus_copies = 0x1042e24;
xm1_stock_finish_movie_stop = 0x10301a4;
xm1_stock_stop_contrast = 0x10321b0;
xm1_stock_clear_overlay = 0x1037a60;
xm1_stock_clear_overlay_counts = 0x10393b4;
xm1_stock_stop_scene_search = 0xf4ebf0;
xm1_stock_reset_scene_search_inputs = 0xf4ec04;
xm1_stock_stop_scaler_job = 0x105182c;
xm1_stock_abandon_scaler = 0x1035e20;
xm1_stock_resume_scaler = 0x10369c4;
xm1_stock_restart_scaler = 0x1036518;
xm1_stock_reset_process = 0x103c618;
xm1_stock_prepare_process = 0x103c91c;
xm1_stock_clear_frame_memory = 0x1042c38;
xm1_stock_request_start = 0x16fea38;
xm1_stock_request_press = 0x16fea38;
xm1_stock_request_metered = 0x16fea38;
xm1_stock_request_shot = 0x16fea38;
xm1_stock_request_stop = 0x16fea38;
xm1_stock_request_word = 0x16fea38;
xm1_stock_request_rate = 0x16fea38;
xm1_stock_live_state = 0x16fec34;
xm1_stock_live_callbacks = 0x16fe9bc;
xm1_stock_overlay_held = 0x17037cc;
xm1_stock_face_search = 0x170332c;

SECTIONS
{
  .entry.10289ec 0x10289ec : { LONG(0xea000000 | (((xm1_live_shot_second_field - 0x10289ec - 8) >> 2) & 0xffffff)) }
  .entry.1028a80 0x1028a80 : { LONG(0xea000000 | (((xm1_live_shot_first_field - 0x1028a80 - 8) >> 2) & 0xffffff)) }
  .entry.1028c4c 0x1028c4c : { LONG(0xea000000 | (((xm1_live_on_stop - 0x1028c4c - 8) >> 2) & 0xffffff)) }
  .entry.1029584 0x1029584 : { LONG(0xea000000 | (((xm1_live_on_shot_first_field - 0x1029584 - 8) >> 2) & 0xffffff)) }
  .entry.1029d00 0x1029d00 : { LONG(0xea000000 | (((xm1_live_on_shot - 0x1029d00 - 8) >> 2) & 0xffffff)) }
  .entry.102a058 0x102a058 : { LONG(0xea000000 | (((xm1_live_on_shot_second_field - 0x102a058 - 8) >> 2) & 0xffffff)) }
  .entry.102d1d8 0x102d1d8 : { LONG(0xea000000 | (((xm1_live_on_rate - 0x102d1d8 - 8) >> 2) & 0xffffff)) }
  .entry.102d4e8 0x102d4e8 : { LONG(0xea000000 | (((xm1_live_on_double_balance - 0x102d4e8 - 8) >> 2) & 0xffffff)) }
  .entry.1031928 0x1031928 : { LONG(0xea000000 | (((xm1_live_on_shown - 0x1031928 - 8) >> 2) & 0xffffff)) }
  .entry.1031ad4 0x1031ad4 : { LONG(0xea000000 | (((xm1_live_first_field - 0x1031ad4 - 8) >> 2) & 0xffffff)) }
  .entry.1031b78 0x1031b78 : { LONG(0xea000000 | (((xm1_live_second_field - 0x1031b78 - 8) >> 2) & 0xffffff)) }
  .entry.1031c54 0x1031c54 : { LONG(0xea000000 | (((xm1_live_display - 0x1031c54 - 8) >> 2) & 0xffffff)) }
  .entry.1031ca8 0x1031ca8 : { LONG(0xea000000 | (((xm1_live_on_second_field - 0x1031ca8 - 8) >> 2) & 0xffffff)) }
  .entry.1031dc0 0x1031dc0 : { LONG(0xea000000 | (((xm1_live_on_display - 0x1031dc0 - 8) >> 2) & 0xffffff)) }
  .entry.103243c 0x103243c : { LONG(0xea000000 | (((xm1_live_on_first_field - 0x103243c - 8) >> 2) & 0xffffff)) }
  .entry.10324e8 0x10324e8 : { LONG(0xea000000 | (((xm1_live_on_start - 0x10324e8 - 8) >> 2) & 0xffffff)) }
  .entry.1032b40 0x1032b40 : { LONG(0xea000000 | (((xm1_live_press_display - 0x1032b40 - 8) >> 2) & 0xffffff)) }
  .entry.1032b94 0x1032b94 : { LONG(0xea000000 | (((xm1_live_press_display - 0x1032b94 - 8) >> 2) & 0xffffff)) }
  .entry.1032c34 0x1032c34 : { LONG(0xea000000 | (((xm1_live_press_first_field - 0x1032c34 - 8) >> 2) & 0xffffff)) }
  .entry.1032cb0 0x1032cb0 : { LONG(0xea000000 | (((xm1_live_press_second_field - 0x1032cb0 - 8) >> 2) & 0xffffff)) }
  .entry.1032d4c 0x1032d4c : { LONG(0xea000000 | (((xm1_live_on_start_press - 0x1032d4c - 8) >> 2) & 0xffffff)) }
  .entry.1033004 0x1033004 : { LONG(0xea000000 | (((xm1_live_on_press_first_field - 0x1033004 - 8) >> 2) & 0xffffff)) }
  .entry.10330c0 0x10330c0 : { LONG(0xea000000 | (((xm1_live_on_press_second_field - 0x10330c0 - 8) >> 2) & 0xffffff)) }
  .entry.1033240 0x1033240 : { LONG(0xea000000 | (((xm1_live_on_press_display - 0x1033240 - 8) >> 2) & 0xffffff)) }
  .entry.1033344 0x1033344 : { LONG(0xea000000 | (((xm1_live_metered_display - 0x1033344 - 8) >> 2) & 0xffffff)) }
  .entry.103357c 0x103357c : { LONG(0xea000000 | (((xm1_live_metered_second_field - 0x103357c - 8) >> 2) & 0xffffff)) }
  .entry.1033844 0x1033844 : { LONG(0xea000000 | (((xm1_live_metered_first_field - 0x1033844 - 8) >> 2) & 0xffffff)) }
  .entry.1033b90 0x1033b90 : { LONG(0xea000000 | (((xm1_live_on_start_metered - 0x1033b90 - 8) >> 2) & 0xffffff)) }
  .entry.1033e00 0x1033e00 : { LONG(0xea000000 | (((xm1_live_on_metered_first_field - 0x1033e00 - 8) >> 2) & 0xffffff)) }
  .entry.1033e40 0x1033e40 : { LONG(0xea000000 | (((xm1_live_on_metered_second_field - 0x1033e40 - 8) >> 2) & 0xffffff)) }
  .entry.1033ee8 0x1033ee8 : { LONG(0xea000000 | (((xm1_live_on_metered_display - 0x1033ee8 - 8) >> 2) & 0xffffff)) }
  .gate.1032a98 0x1032a98 : { LONG(0xeb000000 | (((xm1_live_start_readout - 0x1032a98 - 8) >> 2) & 0xffffff)) }
  .text 0x13c2000 : { KEEP(*(.text.xm1_live_*)) *(.text .text.*) *(.rodata .rodata.* .data.rel.ro .data.rel.ro.*) }
  .forbidden : { *(.data .data.* .bss .bss.* .got .got.* COMMON) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(SIZEOF(.forbidden) == 0, "writable data")
ASSERT(ADDR(.text) + SIZEOF(.text) <= 0x13c8000, "the live view leaves its range")
