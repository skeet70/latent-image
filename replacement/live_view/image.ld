/* The steady live view in the range that closed stock code left, behind a branch at each of stock's entries. */
ENTRY(xm1_live_first_field)

xm1_stock_enter_critical = 0x7235d8;
xm1_stock_leave_critical = 0x7236b0;
xm1_stock_current_task = 0x723cb8;
xm1_stock_send = 0x72503c;
xm1_stock_sensor_mode = 0xedb590;
xm1_stock_mode_is_extended = 0xef6884;
xm1_stock_get_readout = 0xed8b10;
xm1_stock_set_readout = 0xed8b6c;
xm1_stock_stamp_readout = 0xedb51c;
xm1_stock_get_exposure = 0xed8af4;
xm1_stock_set_exposure = 0xed8b2c;
xm1_stock_set_targets = 0xed9378;
xm1_stock_aperture_index = 0x76d9c8;
xm1_stock_aperture_position = 0x76da84;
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
xm1_stock_paired_second_field = 0x102fc44;
xm1_stock_finish_stop = 0x10301a4;
xm1_stock_draw_overlay = 0x103743c;
xm1_stock_step_scaler = 0x1035f6c;
xm1_stock_search_faces = 0x1030ed4;
xm1_stock_place_movie_picture = 0x102cae4;
xm1_stock_reduce_movie_frame = 0x1031664;
xm1_stock_request_rate = 0x16fea38;
xm1_stock_live_state = 0x16fec34;
xm1_stock_live_callbacks = 0x16fe9bc;
xm1_stock_overlay_held = 0x17037cc;
xm1_stock_face_search = 0x170332c;

SECTIONS
{
  .entry.102d1d8 0x102d1d8 : { LONG(0xea000000 | (((xm1_live_on_rate - 0x102d1d8 - 8) >> 2) & 0xffffff)) }
  .entry.1031928 0x1031928 : { LONG(0xea000000 | (((xm1_live_on_shown - 0x1031928 - 8) >> 2) & 0xffffff)) }
  .entry.1031ad4 0x1031ad4 : { LONG(0xea000000 | (((xm1_live_first_field - 0x1031ad4 - 8) >> 2) & 0xffffff)) }
  .entry.1031b78 0x1031b78 : { LONG(0xea000000 | (((xm1_live_second_field - 0x1031b78 - 8) >> 2) & 0xffffff)) }
  .entry.1031c54 0x1031c54 : { LONG(0xea000000 | (((xm1_live_display - 0x1031c54 - 8) >> 2) & 0xffffff)) }
  .entry.1031ca8 0x1031ca8 : { LONG(0xea000000 | (((xm1_live_on_second_field - 0x1031ca8 - 8) >> 2) & 0xffffff)) }
  .entry.1031dc0 0x1031dc0 : { LONG(0xea000000 | (((xm1_live_on_display - 0x1031dc0 - 8) >> 2) & 0xffffff)) }
  .entry.103243c 0x103243c : { LONG(0xea000000 | (((xm1_live_on_first_field - 0x103243c - 8) >> 2) & 0xffffff)) }
  .gate.10327b8 0x10327b8 : { LONG(0xeb000000 | (((xm1_live_start_readout - 0x10327b8 - 8) >> 2) & 0xffffff)) }
  .gate.1032a98 0x1032a98 : { LONG(0xeb000000 | (((xm1_live_start_readout - 0x1032a98 - 8) >> 2) & 0xffffff)) }
  .text 0x13c2000 : { KEEP(*(.text.xm1_live_*)) *(.text .text.*) *(.rodata .rodata.* .data.rel.ro .data.rel.ro.*) }
  .forbidden : { *(.data .data.* .bss .bss.* .got .got.* COMMON) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(SIZEOF(.forbidden) == 0, "writable data")
ASSERT(ADDR(.text) + SIZEOF(.text) <= 0x13e2f70, "the live view leaves its range")
ASSERT(ADDR(.text) + SIZEOF(.text) <= 0x13c8000, "the live view leaves its range")
