ENTRY(xm1_playback_task_dispatch)
player_stock_dispatch = 0x0120b778;
player_post = 0x0121a73c;
player_notify = 0x0072b680;
player_open = 0x0071c648;
player_position = 0x0071c8d8;
player_read = 0x0071c6fc;
player_close = 0x0071c7bc;
player_file_information = 0x0071ce84;
player_decoder_initialize = 0x012200a4;
player_decoder_reset_state = 0x012200c4;
player_decoder_prefix = 0x0122013c;
player_decoder_start = 0x00d9882c;
player_decoder_restart = 0x00d988a8;
player_decoder_release = 0x0122026c;
player_timer_start = 0x0069b328;
player_timer_cancel = 0x0069b7a4;
player_configuration = 0x0069f8fc;
player_scaler_acquire = 0x006df094;
player_scaler_configure = 0x006df978;
player_scaler_start = 0x006df134;
player_scaler_abort = 0x006df0d8;
player_scaler_release = 0x006df0c4;
player_copy_acquire = 0x00da9824;
player_copy_configure = 0x00da9914;
player_copy_start = 0x00da98f4;
player_copy_result = 0x00da9a60;
player_copy_abort = 0x00da9868;
player_copy_release = 0x00da9854;
player_show = 0x01232274;
player_show_mask = 0x006d0498;
player_request_frame = 0x006dcb60;
player_swap_buffers = 0x0121c9f8;
SECTIONS {
  /* Pieces of stock's machines that 0.1 leaves out: Wi-Fi (90 to 93), the slide show (13, then 17 to 19 and 85, there
     with 65 of panorama), and Wi-Fi again. The gaps between them belong to stock. */
  .view 0x01208948 : { *(.text.*xm1_player4view*) *(.text.*xm1_player4zoom*) *(.text.*xm1_player6border*) *(.text.*4core*) }
  .call 0x012154b0 : { KEEP(*(.text.playback_task_call)) }
  .session 0x01222828 : { *(.text.*xm1_player7session*) *(.text.*compiler_builtins*) *(.text.xm1_playback_task_dispatch) }
  .task 0x0122cd80 : { *(.text.*xm1_playback_task4task*) *(.text.*playback_task5stock*) }
  .rest 0x012578b8 : { *(.text*) *(.rodata*) *(.data*) *(.bss*) *(COMMON) }
  .symtab 0 : { *(.symtab) }
  .strtab 0 : { *(.strtab) }
  .shstrtab 0 : { *(.shstrtab) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.eh_frame*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}
ASSERT(SIZEOF(.call) == 4, "the changed call is missing")
ASSERT(ADDR(.task) + SIZEOF(.task) <= 0x0122fd70, "the task leaves its piece")
ASSERT(ADDR(.session) + SIZEOF(.session) <= 0x012250fc, "the session leaves its piece")
ASSERT(ADDR(.view) + SIZEOF(.view) <= 0x0120ae08, "the view leaves its piece")
ASSERT(ADDR(.rest) + SIZEOF(.rest) <= 0x01259b50, "the rest leaves its piece")
