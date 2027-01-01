EXTERN(XM1_KERNEL_BOUNDARY)
ENTRY(xm1_develop_dispatch)
xm1_stock_61df44 = 0x61df44;
xm1_stock_61d8a4 = 0x61d8a4;
xm1_stock_61d59c = 0x61d59c;
xm1_stock_61d618 = 0x61d618;
xm1_stock_61d5f0 = 0x61d5f0;
xm1_stock_61d65c = 0x61d65c;
xm1_kernel_console9 = 0x41a34;
xm1_kernel_critical_enter = 0x7235d8;
xm1_kernel_critical_exit = 0x7236b0;
xm1_pipeline_objects_free = 0xe47188;
xm1_pictures_pool_size = 0xe44e98;
xm1_pictures_pool_next = 0xe47070;
xm1_pictures_pool_at = 0xe44e1c;
xm1_pictures_pool_owned = 0xe44dbc;
xm1_pictures_pool_take = 0xe6da74;
xm1_pictures_pool_keep = 0xe46b68;
xm1_pictures_pool_give_back = 0xe46090;
xm1_pictures_exposure_settings = 0xe52950;
xm1_pictures_exposure_time_block = 0xeb2eb8;
xm1_pictures_default_rectangle = 0x7378cc;
xm1_pictures_exposure_sensitivity = 0xe76504;
xm1_pictures_exposure_record = 0xeb3464;
xm1_pictures_record_number = 0x75db54;
xm1_pictures_record_closes = 0x75dbb4;
xm1_pictures_record_levels = 0x75db84;
xm1_pictures_exposure_levels = 0xeb2bb0;
xm1_pictures_small_image_take = 0xe884c4;
xm1_pictures_small_image_at = 0xe883f0;
xm1_pictures_exposure_block_a = 0xeb2b5c;
xm1_pictures_exposure_block_b = 0xeb2fd8;
xm1_pictures_exposure_block_c = 0xeb30f8;
xm1_pictures_exposure_block_d = 0xeb3218;
xm1_pictures_exposure_block_e = 0xeb3338;
xm1_pictures_start_exposure = 0xef9064;
xm1_pictures_detector_reset = 0xe8f738;
xm1_pictures_detector_run = 0xe8f8b4;
xm1_pictures_detector_wanted = 0xe75bf8;
xm1_pictures_live_detector_stop = 0xeecd94;
xm1_pictures_profile_in_use = 0x72dc5c;
xm1_pictures_small_image_give_back = 0xe88448;
xm1_pictures_review_decide = 0xe7b9a8;
xm1_pictures_sensor_faces = 0x73a8e0;
xm1_pictures_settings_to_state = 0xe4e830;
xm1_pictures_state_defaults = 0x72d334;
xm1_pictures_setting_3258 = 0x730cc4;
xm1_pictures_setting_3240 = 0x730bac;
xm1_pictures_setting_3244 = 0x730bec;
xm1_pictures_setting_3248 = 0x730c2c;
xm1_pictures_setting_3250 = 0x730c80;
xm1_pictures_setting_690 = 0x72d730;
xm1_pictures_oldest_multiple = 0xe7c7fc;
xm1_pictures_exposure_head = 0xeb2838;
xm1_pictures_expand_origin = 0x7393a8;
xm1_pictures_recognised_scene = 0x739114;
xm1_pictures_new_exposure = 0xeb26ac;
xm1_pictures_exposure_from_first = 0xe6e8bc;
xm1_pictures_take_exposure_head = 0xeb276c;
xm1_pictures_take_exposure_tail = 0xeb288c;
xm1_pictures_new_block_a = 0xeb2a90;
xm1_pictures_new_block_b = 0xeb2bb0;
xm1_pictures_new_block_c = 0xeb2cd0;
xm1_pictures_new_block_d = 0xeb2df0;
xm1_pictures_new_block_e = 0xeb2f0c;
xm1_pictures_new_block_f = 0xeb302c;
xm1_pictures_new_block_g = 0xeb314c;
xm1_pictures_new_block_h = 0xeb338c;
xm1_pictures_new_block_i = 0xeb326c;
xm1_pictures_take_background = 0xe88cc0;
xm1_pictures_background_of = 0xe87a6c;
xm1_pictures_clear_background = 0xe92328;
xm1_pictures_take_group = 0xe87b0c;
xm1_pictures_move_on = 0xe8d82c;
xm1_pictures_pool_unused = 0xe46f20;
xm1_pictures_pool_free = 0xe6daa4;
xm1_pictures_stop_faces = 0xe7ed60;
xm1_pictures_exposure_goes_on = 0xe7a2c4;
xm1_pictures_prepare_recording = 0xe80318;
xm1_pictures_add_bracket_picture = 0xe81a34;
xm1_pictures_give_back_references = 0xe750b8;
xm1_pictures_first_multiple = 0xe7c1e0;
xm1_pictures_copy_settings = 0xe7e31c;
xm1_pictures_find_threshold = 0x733dd0;
xm1_pictures_send = 0x72503c;
xm1_pictures_this_task = 0x723cb8;
xm1_pictures_not_sent = 0xe87dd4;
xm1_pictures_end_wait = 0xe6e368;
xm1_pictures_capture_messages = 0xe6dfd4;
xm1_pictures_event_4 = 0xe6f720;
xm1_pictures_event_157 = 0xe79124;
xm1_pictures_event_158 = 0xe78b1c;
xm1_pictures_event_159 = 0xe786f4;
xm1_pictures_event_161 = 0xe7cb78;
xm1_pictures_event_162 = 0xe6ff08;
xm1_pictures_event_168 = 0xe785b0;
xm1_pictures_event_175 = 0xe784d4;
xm1_pictures_event_196_may = 0xe7498c;
xm1_pictures_event_196 = 0xe73e20;
xm1_pictures_event_198 = 0xe75888;
xm1_pictures_event_200 = 0xe7e90c;
xm1_pictures_event_202 = 0xe76580;
xm1_pictures_event_208 = 0xe7b880;
xm1_pictures_event_209 = 0xe838bc;
xm1_pictures_wait_in_background = 0xe6ed98;
xm1_pictures_take_exposure_data = 0xe7f67c;
xm1_pictures_share_exposure_data = 0xe7f454;
xm1_pictures_free_request_block = 0xe6dac8;
PHDRS { code PT_LOAD FLAGS(5); data PT_LOAD FLAGS(6); report PT_LOAD FLAGS(7); }
SECTIONS
{
  . = 0x1300000;
  /* The emulator names the store that starts the still processor by its address. */
  .text : { KEEP(*(.text.xm1_pipeline_sensor_start_output)) KEEP(*(.text.xm1_develop_dispatch)) KEEP(*(.text.xm1_develop_*)) KEEP(*(.text.xm1_pipeline_*)) KEEP(*(.text.xm1_buffers_*)) KEEP(*(.text.xm1_pictures_*)) KEEP(*(.text.rb_media_permit_*)) KEEP(*(.text.xm1_save_*)) *(.text .text.*) } :code
  .rodata : { *(.rodata .rodata.*) } :code
  .data : { *(.data .data.*) *(.bss .bss.*) *(COMMON) BYTE(0) } :data
  ASSERT(. <= 0x139ff00, "development reaches the picture report")
  .report 0x139ff00 : { KEEP(*(.report)) } :report
  ASSERT(. <= 0x13a0000, "development leaves its place in the closed Wi-Fi code")
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.comment) }
}
