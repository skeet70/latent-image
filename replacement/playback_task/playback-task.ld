ENTRY(xm1_playback_task_dispatch)
EXTERN(xm1_player_command xm1_player_state)
player_stock_dispatch = 0x0120b778;
player_post = 0x0121a73c;
player_notify = 0x0072b680;
player_send = 0x0072503c;
player_find = 0x0070f8b8;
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
player_critical_enter = 0x007235d8;
player_critical_leave = 0x007236b0;
player_interrupt_acquire = 0x0064e918;
player_interrupt_release = 0x0064eb20;
player_cache = 0x00042634;
player_scaler_claim = 0x0068bf44;
player_scaler_give_back = 0x0068bfe0;
player_scaler_clear_interrupts = 0x0068cab4;
player_scaler_configure = 0x006df978;
player_scaler_latch = 0x0068c9a8;
player_scaler_enable_interrupts = 0x0068cb58;
player_scaler_disable_interrupts = 0x0068cbd0;
player_scaler_go = 0x0068c0c0;
player_copy_claim = 0x0068d86c;
player_copy_give_back = 0x0068d8f8;
player_copy_clear_interrupts = 0x0068dcc4;
player_copy_program = 0x0068d9c0;
player_copy_enable_interrupts = 0x0068dd60;
player_copy_disable_interrupts = 0x0068ddcc;
player_copy_read_status = 0x0068dc64;
player_copy_acknowledge = 0x0068dc94;
player_copy_go = 0x0068dc28;
player_show = 0x01232274;
player_show_mask = 0x006d0498;
player_request_frame = 0x006dcb60;
player_swap_buffers = 0x0121c9f8;
player_zoom_level = 0x0121b258;
player_zoom_moves = 0x0121b1bc;
/* The composition moves this word to where every driver and the shot see it. */
xm1_lost_devices = ADDR(.lost_devices);
SECTIONS {
  .call 0x012154b0 : { KEEP(*(.text.playback_task_call)) }
  /* In the Wi-Fi code that CL1 closes. The image has loaded before stock's playback task first receives. */
  .body 0x012e0000 : { *(.text*) *(.rodata*) *(.data*) *(.bss*) *(COMMON) }
  /* The owned interface reads this place: Player/contract-ui3.md. */
  .player_state 0x012eff00 : { KEEP(*(.player_state)) }
  .lost_devices 0x012efff0 : { LONG(0) }
  .symtab 0 : { *(.symtab) }
  .strtab 0 : { *(.strtab) }
  .shstrtab 0 : { *(.shstrtab) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.eh_frame*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}
ASSERT(SIZEOF(.call) == 4, "the changed call is missing")
ASSERT(ADDR(.body) + SIZEOF(.body) <= ADDR(.player_state), "the player leaves its place")
