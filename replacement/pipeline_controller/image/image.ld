ENTRY(xm1_p8_set_auxiliary)

p8_cfg_byte = 0x69f8fc;
p8_cfg_halfword = 0x69fec8;
p8_cfg_signed_halfword = 0x69ff7c;
p8_collapse_index = 0x746834;
p8_transform_index = 0x7468b8;
p8_split_index = 0x74677c;
p8_filter_level = 0xd9fc84;
p8_pin_mode = 0x741c7c;
p8_panel_line = 0x6d0f6c;
p8_faces_start = 0x106631c;
p8_faces_load = 0x10663e0;
p8_faces_close = 0x106635c;
p8_faces_reset = 0x106637c;
p8_faces_list = 0x106638c;

SECTIONS
{
  . = 0xf2e754;
  .panic_forbidden : { *(.text.panic_forbidden) }
  .text : { *(.text .text.*) }
  .rodata : { *(.rodata .rodata.*) }
  .writable : { *(.data .data.* .bss .bss.* COMMON) }
  /DISCARD/ : { *(.ARM.exidx* .ARM.extab* .ARM.attributes .note* .comment* .debug* .llvm_addrsig) }
}

ASSERT(. <= 0xf2ef0c, "pipeline controller exceeds its retired extent")
ASSERT(SIZEOF(.writable) == 0, "pipeline controller has allocated writable state")
ASSERT(SIZEOF(.panic_forbidden) == 0, "pipeline controller reaches a panic")
