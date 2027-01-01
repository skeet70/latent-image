/* Message 0x3c02 in stock's handler and in what stock alone calls for it, for live view's 0x3d01 and for 0xf7a4c8, whose entries
   stay. The code goes where it fits (`--enable-non-contiguous-regions`). */
ENTRY(xm1_targets_message)

xm1_stock_cell_number = 0xef7380;
xm1_stock_cell_level = 0xef74d0;
xm1_stock_number_level = 0xef74e4;
xm1_stock_cell_setting = 0xfa68ac;
xm1_stock_readout_level = 0xef5310;
xm1_stock_step_level = 0x746bf8;
xm1_stock_profile_level = 0x772f28;
xm1_stock_has_line = 0xf7e364;
xm1_stock_limits = 0xf60048;
xm1_stock_is_past = 0xf69418;
xm1_stock_search = 0xf72ea4;
xm1_stock_excess = 0xf5f368;
xm1_stock_follows_past = 0xf6efcc;
xm1_stock_sensor_choice = 0xef773c;
xm1_stock_line = 0xf77c8c;
xm1_stock_line_kind = 0xf77ed4;
xm1_stock_line_level = 0xf79140;
xm1_stock_line_setting = 0xf78810;
xm1_stock_line_range = 0xf78440;
xm1_stock_nearest_step = 0xf77ef8;
xm1_stock_farthest_step = 0xf77f84;
xm1_stock_window = 0xf789b4;
xm1_stock_highest_step = 0x746804;
xm1_stock_neighbours = 0xf78188;
xm1_stock_least_level = 0xf78d24;
xm1_stock_placed = 0xf78bc8;
xm1_stock_split = 0xf7882c;
xm1_stock_line_readout = 0xf73bf4;
xm1_stock_asked_range = 0xf785b8;
xm1_stock_settle = 0xf7a0cc;
xm1_stock_is_second_group = 0xf71470;
xm1_stock_compensation = 0x746a80;
xm1_stock_forced = 0xeea030;
xm1_stock_forced_readout = 0xeea094;
xm1_stock_trace = 0x72872c;
xm1_stock_setting = 0x69f8fc;
memset = 0x742154;
memcpy = 0x89d908;
__aeabi_memcpy = 0x89d908;
__aeabi_memcpy4 = 0x89d908;
__aeabi_memcpy8 = 0x89d908;
memmove = 0x89d908;
__aeabi_memmove = 0x89d908;
__aeabi_memmove4 = 0x89d908;
__aeabi_memmove8 = 0x89d908;
__aeabi_uidiv = 0x4d978;
__aeabi_idiv = 0x89aa90;

MEMORY
{
  HANDLER (rx) : ORIGIN = 0xf49668, LENGTH = 4
  RESPONSE (rx) : ORIGIN = 0xf5f734, LENGTH = 4
  OFFSET (rx) : ORIGIN = 0xf5f86c, LENGTH = 4
  TARGETS (rx) : ORIGIN = 0xf66e3c, LENGTH = 4
  HALVED (rx) : ORIGIN = 0xf788dc, LENGTH = 4
  PAST_LINE (rx) : ORIGIN = 0xf79178, LENGTH = 4
  AT_STEP (rx) : ORIGIN = 0xf79a6c, LENGTH = 4
  ALONG (rx) : ORIGIN = 0xf79e48, LENGTH = 4
  CODE0 (rx) : ORIGIN = 0xf66e40, LENGTH = 0xf68b14 - 0xf66e40
  CODE1 (rx) : ORIGIN = 0xf66080, LENGTH = 0xf66e3c - 0xf66080
  CODE2 (rx) : ORIGIN = 0xf7948c, LENGTH = 0xf797f0 - 0xf7948c
  CODE3 (rx) : ORIGIN = 0xf79e4c, LENGTH = 0xf7a0cc - 0xf79e4c
  CODE4 (rx) : ORIGIN = 0xf5f870, LENGTH = 0xf5f9fc - 0xf5f870
  CODE5 (rx) : ORIGIN = 0xf7917c, LENGTH = 0xf792e4 - 0xf7917c
  CODE6 (rx) : ORIGIN = 0xf5f738, LENGTH = 0xf5f86c - 0xf5f738
  CODE7 (rx) : ORIGIN = 0xf79a70, LENGTH = 0xf79b94 - 0xf79a70
  CODE8 (rx) : ORIGIN = 0xf788e0, LENGTH = 0xf78980 - 0xf788e0
  CODE9 (rx) : ORIGIN = 0xf60198, LENGTH = 0xf601fc - 0xf60198
  CODE10 (rx) : ORIGIN = 0xf4966c, LENGTH = 0xf4968c - 0xf4966c
}

SECTIONS
{
  .handler : { LONG(0xea000000 | (((xm1_targets_message - 0xf49668 - 8) >> 2) & 0xffffff)) } > HANDLER
  .response : { LONG(0xea000000 | (((xm1_targets_response - 0xf5f734 - 8) >> 2) & 0xffffff)) } > RESPONSE
  .offset : { LONG(0xea000000 | (((xm1_targets_offset - 0xf5f86c - 8) >> 2) & 0xffffff)) } > OFFSET
  .targets : { LONG(0xea000000 | (((xm1_targets - 0xf66e3c - 8) >> 2) & 0xffffff)) } > TARGETS
  .halved : { LONG(0xea000000 | (((xm1_targets_halved - 0xf788dc - 8) >> 2) & 0xffffff)) } > HALVED
  .past_line : { LONG(0xea000000 | (((xm1_targets_past_line - 0xf79178 - 8) >> 2) & 0xffffff)) } > PAST_LINE
  .at_step : { LONG(0xea000000 | (((xm1_targets_at_step - 0xf79a6c - 8) >> 2) & 0xffffff)) } > AT_STEP
  .along : { LONG(0xea000000 | (((xm1_targets_along - 0xf79e48 - 8) >> 2) & 0xffffff)) } > ALONG
  .text0 : { *(.text .text.*) *(.rodata .rodata.*) } > CODE0
  .text1 : { *(.text .text.*) *(.rodata .rodata.*) } > CODE1
  .text2 : { *(.text .text.*) *(.rodata .rodata.*) } > CODE2
  .text3 : { *(.text .text.*) *(.rodata .rodata.*) } > CODE3
  .text4 : { *(.text .text.*) *(.rodata .rodata.*) } > CODE4
  .text5 : { *(.text .text.*) *(.rodata .rodata.*) } > CODE5
  .text6 : { *(.text .text.*) *(.rodata .rodata.*) } > CODE6
  .text7 : { *(.text .text.*) *(.rodata .rodata.*) } > CODE7
  .text8 : { *(.text .text.*) *(.rodata .rodata.*) } > CODE8
  .text9 : { *(.text .text.*) *(.rodata .rodata.*) } > CODE9
  .text10 : { *(.text .text.*) *(.rodata .rodata.*) } > CODE10
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > CODE0
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(SIZEOF(.forbidden) == 0, "writable data")
