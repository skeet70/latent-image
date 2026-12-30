MEMORY { INCLUDE fixed-memory.ld }
ENTRY(xm1_root_task)
INCLUDE root-services.ld
PHDRS {
  code PT_LOAD FLAGS(5);
  data PT_LOAD FLAGS(6);
  receipt_code PT_LOAD FLAGS(5);
  receipt_data PT_LOAD FLAGS(6);
}
SECTIONS {
  .text : { __fixed_body_start = .; KEEP(*(.text.xm1_root_task)) *(.text*) *(.rodata*) } > OWNED_FIXED :code
  .data ALIGN(32) : { KEEP(*(.data.root_milestones)) __root_milestones_end = .; } > OWNED_FIXED :data
  .receipt_text : { KEEP(*(.startup_receipt_text)) } > OWNED_FIXED :receipt_code
  .receipt_data ALIGN(32) : { KEEP(*(.startup_receipt_data)) __fixed_body_end = .; } > OWNED_FIXED :receipt_data
  .bss (NOLOAD) : { __fixed_bss_start = .; *(.bss*) *(COMMON) __fixed_bss_end = .; } > OWNED_FIXED :receipt_data
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.note*) *(.comment*) }
}
ASSERT(xm1_root_task == __fixed_body_start, "Root task entry moved")
ASSERT(XM1_ROOT_MILESTONES == ADDR(.data) && SIZEOF(.data) == 64 && SIZEOF(.bss) == 0, "Root milestones must be file-backed")
ASSERT(SIZEOF(.receipt_text) == 0 || ADDR(.receipt_text) == __root_milestones_end, "startup receipt code moved")
ASSERT(SIZEOF(.receipt_data) == 0 || SIZEOF(.receipt_data) == 64, "startup receipt lanes must be file-backed")

PROVIDE(xm1_init_lane_uncached = ADDR(.receipt_data) + 0x40000000);
PROVIDE(xm1_ui_lane_uncached = 32 + ADDR(.receipt_data) + 0x40000000);
PROVIDE(init_after_push = 0xd985a8);
PROVIDE(init_check_settings = 0xed4acc);
PROVIDE(init_after_settings = 0xd985d8);
PROVIDE(init_next_constructor = 0xed2b00);
PROVIDE(ui_after_entry_marker = 0xc22f6c);
PROVIDE(ui_after_av_compare = 0xbfb178);
PROVIDE(ui_after_controller_marker = 0xc22f90);
PROVIDE(ui_normal_receive = 0xdb5124);
PROVIDE(ui_after_receive_marker = 0xc2321c);
PROVIDE(ui_after_pump_marker = 0xc231ec);
