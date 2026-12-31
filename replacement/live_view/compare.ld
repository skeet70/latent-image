/* A free window for the comparison with stock. No image links it. */
ENTRY(xm1_live_first_field)

xm1_stock_enter_critical = 0x7235d8;
xm1_stock_leave_critical = 0x7236b0;
xm1_stock_current_task = 0x723cb8;
xm1_stock_send = 0x72503c;
xm1_stock_sensor_mode = 0xedb590;
xm1_stock_mode_is_extended = 0xef6884;
xm1_stock_frame_time = 0x1005f60;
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
xm1_stock_live_state = 0x16fec34;
xm1_stock_live_callbacks = 0x16fe9bc;
xm1_stock_overlay_held = 0x1703734;
xm1_stock_face_search = 0x170332c;

SECTIONS
{
  . = 0x07000000;
  .text : { KEEP(*(.text.xm1_live_*)) *(.text .text.*) *(.rodata .rodata.*) }
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(SIZEOF(.forbidden) == 0, "writable data")
