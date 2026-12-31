/* For the suite alone. In an image the questions are part of development. */
ENTRY(xm1_pictures_class)
xm1_develop_loadtest_current = 0x73abec;
xm1_develop_loadtest_setting = 0x73ac60;
xm1_buffers_configuration_byte = 0x69f8fc;
xm1_pipeline_objects_free = 0xe47188;
xm1_pictures_pool_size = 0xe44e98;
xm1_pictures_pool_next = 0xe47070;
xm1_pictures_pool_at = 0xe44e1c;
xm1_pictures_pool_owned = 0xe44dbc;
xm1_pictures_pool_take = 0xe6da74;
xm1_pictures_pool_keep = 0xe46b68;
xm1_pictures_pool_give_back = 0xe46090;
xm1_develop_leave_critical = 0x7236b0;
xm1_develop_enter_critical = 0x7235d8;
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
xm1_pipeline_image_conversion_selection = 0x737cd0;
SECTIONS {
  .text 0xaca420 : { *(.text*) *(.rodata*) }
  .entry.review_kind 0xe6e138 : { KEEP(*(.entry.review_kind)) }
  .entry.tell_exposure_begins 0xe6f280 : { KEEP(*(.entry.tell_exposure_begins)) }
  .entry.tell_exposure_ends 0xe6f44c : { KEEP(*(.entry.tell_exposure_ends)) }
  .entry.bracket 0xe73a74 : { KEEP(*(.entry.bracket)) }
  .entry.in_bracket 0xe73ac0 : { KEEP(*(.entry.in_bracket)) }
  .entry.drive_3_or_7 0xe73b18 : { KEEP(*(.entry.drive_3_or_7)) }
  .entry.drive_1 0xe73b48 : { KEEP(*(.entry.drive_1)) }
  .entry.alone_in_series 0xe7483c : { KEEP(*(.entry.alone_in_series)) }
  .entry.one_exposure 0xe748ac : { KEEP(*(.entry.one_exposure)) }
  .entry.last 0xe748c8 : { KEEP(*(.entry.last)) }
  .entry.is_last 0xe74954 : { KEEP(*(.entry.is_last)) }
  .entry.first 0xe74a84 : { KEEP(*(.entry.first)) }
  .entry.exposures_ended 0xe74b18 : { KEEP(*(.entry.exposures_ended)) }
  .entry.exposures_begun 0xe74c14 : { KEEP(*(.entry.exposures_begun)) }
  .entry.in_series 0xe74c68 : { KEEP(*(.entry.in_series)) }
  .entry.all_reached 0xe74cc8 : { KEEP(*(.entry.all_reached)) }
  .entry.base 0xe74d40 : { KEEP(*(.entry.base)) }
  .entry.composed 0xe74db0 : { KEEP(*(.entry.composed)) }
  .entry.class 0xe75490 : { KEEP(*(.entry.class)) }
  .entry.no_series 0xe754f4 : { KEEP(*(.entry.no_series)) }
  .entry.holds_review 0xe7555c : { KEEP(*(.entry.holds_review)) }
  .entry.dark_frame 0xe75ab0 : { KEEP(*(.entry.dark_frame)) }
  .entry.base_exposed 0xe75b60 : { KEEP(*(.entry.base_exposed)) }
  .entry.tell_exposed 0xe76fb8 : { KEEP(*(.entry.tell_exposed)) }
  .entry.tell_ended 0xe77d4c : { KEEP(*(.entry.tell_ended)) }
  .entry.tell_small_image_ends 0xe79608 : { KEEP(*(.entry.tell_small_image_ends)) }
  .entry.tell_small_image_begins 0xe797b8 : { KEEP(*(.entry.tell_small_image_begins)) }
  .entry.current_kind 0xe79968 : { KEEP(*(.entry.current_kind)) }
  .entry.take_still_buffer 0xe79da8 : { KEEP(*(.entry.take_still_buffer)) }
  .entry.plain_series 0xe7a2dc : { KEEP(*(.entry.plain_series)) }
  .entry.waits_for_review 0xe7a310 : { KEEP(*(.entry.waits_for_review)) }
  .entry.have_room 0xe7a3ec : { KEEP(*(.entry.have_room)) }
  .entry.take_frame 0xe7a9e0 : { KEEP(*(.entry.take_frame)) }
  .entry.request_exposure 0xe7ad80 : { KEEP(*(.entry.request_exposure)) }
  .entry.waits_before_exposure 0xe7b5c4 : { KEEP(*(.entry.waits_before_exposure)) }
  .entry.files 0xe7bc48 : { KEEP(*(.entry.files)) }
  .entry.first_of_frames 0xe7c868 : { KEEP(*(.entry.first_of_frames)) }
  .entry.marks_faces 0xe7c88c : { KEEP(*(.entry.marks_faces)) }
  .entry.needs_small_image 0xe7cbd0 : { KEEP(*(.entry.needs_small_image)) }
  .entry.makes_small_image 0xe7ccec : { KEEP(*(.entry.makes_small_image)) }
  .entry.small_image_ready 0xe7cd80 : { KEEP(*(.entry.small_image_ready)) }
  .entry.composition_allows 0xe7ce9c : { KEEP(*(.entry.composition_allows)) }
  .entry.count 0xe87114 : { KEEP(*(.entry.count)) }
  .entry.after 0xe885b8 : { KEEP(*(.entry.after)) }
  .entry.before 0xe886ec : { KEEP(*(.entry.before)) }
  .entry.numbered 0xe88804 : { KEEP(*(.entry.numbered)) }
  .data : { *(.data*) *(.got*) }
  .bss : { *(.bss*) *(COMMON) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.eh_frame*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}
ASSERT(SIZEOF(.data) == 0 && SIZEOF(.bss) == 0, "the questions have writable statics")
