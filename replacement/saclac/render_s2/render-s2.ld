ENTRY(rb_render_frame_entry)
EXTERN(rb_modal_entry rb_menu_engine_entry rb_render_tree_entry rb_render_picker_entry rb_render_pane_entry rb_render_draw_root rb_render_frame_entry rb_render_present rb_render_present_d40094)
PROVIDE(xm1_kernel_console9 = 0x00041a34);
PROVIDE(xm1_kernel_critical_enter = 0x007235d8);
PROVIDE(xm1_kernel_critical_exit = 0x007236b0);
PROVIDE(rb_call_draw_root_prepare = 0x01166200);
PROVIDE(rb_call_loader_uidiv = 0x0004d978);
PROVIDE(rb_call_modal_query = 0x0063a0f8);
PROVIDE(rb_call_redraw = 0x00d38d98);
PROVIDE(rb_call_stage_open = 0x00d3d858);
PROVIDE(rb_call_transition = 0x00c12aac);
PROVIDE(rb_lifecycle_class = 0x0061d1f4);
PROVIDE(rb_lifecycle_current = 0x0061c93c);
PROVIDE(rb_lifecycle_mode_d0 = 0x006394d0);
PROVIDE(rb_lifecycle_node = 0x0061d154);
PROVIDE(rb_lifecycle_token = 0x0061d244);
PROVIDE(rb_render_stock_6c7318 = 0x006c7318);
PROVIDE(rb_render_stock_6d7f30 = 0x006d7f30);
PROVIDE(xm1_stock_61df44 = 0x0061df44);
PROVIDE(xm1_stock_61d8a4 = 0x0061d8a4);
PROVIDE(xm1_stock_61d59c = 0x0061d59c);
PROVIDE(xm1_stock_61d618 = 0x0061d618);
PROVIDE(xm1_stock_61d5f0 = 0x0061d5f0);
PROVIDE(xm1_stock_61d65c = 0x0061d65c);
PROVIDE(xm1_bank_current_selection = 0x006439e0);
PROVIDE(xm1_stock_635944 = 0x00635944);
PROVIDE(xm1_backup_diagnostic726c74 = 0x00726c74);
PROVIDE(xm1_backup_write6a59b8 = 0x006a59b8);
PROVIDE(xm1_backup_report633594 = 0x00633594);
MEMORY {
  INCLUDE fixed-memory.ld
}
PHDRS {
  code PT_LOAD FLAGS(5);
  ro PT_LOAD FLAGS(4);
  data PT_LOAD FLAGS(6);
  zero PT_LOAD FLAGS(6);
}
SECTIONS {
  .text __render_link_base : {
    __render_body_start = .;
    *(.text .text.*)
  } > OWNED_FIXED :code
  .rodata ALIGN(4) : {
    *(.rodata .rodata.* .data.rel.ro .data.rel.ro.*)
    *(.menu_engine.rodata*)
    . = ALIGN(4);
  } > OWNED_FIXED :ro
  .menu_engine_stack ALIGN(8) : {
    KEEP(*(.data.rb_menu_engine_stack_state))
    . = ALIGN(8);
    __rb_menu_engine_stack_bottom = .;
    . += 0x128;
    __rb_menu_engine_stack_limit = .;
    . += 0x980;
    __rb_menu_engine_stack_top = .;
  } > OWNED_FIXED :data =0xa5c3c3a5
  .data 0xb10000 : {
    KEEP(*(.data.rb_render_frame_record))
    *(.data .data.*) *(.sdata*) *(.got*)
    . = ALIGN(8);
    __render_body_end = .;
  } > OWNED_FIXED :data
  .bss (NOLOAD) : ALIGN(8) {
    *(.bss .bss.*) *(COMMON)
    . = ALIGN(8);
    __render_bss_end = .;
  } > OWNED_FIXED :zero
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) }
}
ASSERT(__render_bss_end <= 0xbf1a00, "S2 render unit reaches the image limit")
ASSERT(rb_render_frame_record == 0xb10000, "render frame record left xm1_trace_wire::journal::state::RENDER_FRAME_RECORD")
