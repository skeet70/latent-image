ENTRY(xm1_scanout_commit)
EXTERN(xm1_scanout_isr_one xm1_scanout_isr_zero xm1_scanout_scheduler_register xm1_scanout_capture
       xm1_scanout_item_configuration xm1_scanout_range_packet xm1_scanout_range_enabled
       xm1_scanout_group_options xm1_scanout_commit xm1_scanout_commit_zero xm1_scanout_commit_one
       xm1_scanout_blank xm1_scanout_panel_register_write)
PROVIDE(scanout_enter_critical = 0x007235d8);
PROVIDE(scanout_leave_critical = 0x007236b0);
PROVIDE(scanout_yield = 0x00723ce8);
PROVIDE(scanout_irq_configure = 0x0064e918);
PROVIDE(scanout_irq_release = 0x0064eb20);
PROVIDE(panel_task_priority = 0x00723acc);
PROVIDE(panel_set_task_priority = 0x00723a14);
PROVIDE(panel_diagnostic = 0x00726c74);
PROVIDE(panel_serial_open = 0x0064a65c);
PROVIDE(panel_serial_close = 0x0064bd1c);
PROVIDE(panel_serial_start = 0x0064bf40);
PROVIDE(panel_serial_stop = 0x0064c1cc);
PROVIDE(panel_serial_write = 0x0064c4e0);
PROVIDE(panel_serial_status = 0x0064d29c);
MEMORY {
  INCLUDE fixed-memory.ld
}
PHDRS {
  code PT_LOAD FLAGS(5);
  ro PT_LOAD FLAGS(4);
}
SECTIONS {
  .text __display_link_base : {
    __display_body_start = .;
    *(.text .text.*)
  } > OWNED_FIXED :code
  .rodata ALIGN(4) : {
    *(.rodata .rodata.* .data.rel.ro .data.rel.ro.*)
    . = ALIGN(4);
    __display_body_end = .;
  } > OWNED_FIXED :ro
  .data : { *(.data .data.*) } > OWNED_FIXED
  .bss (NOLOAD) : { *(.bss .bss.*) *(COMMON) } > OWNED_FIXED
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) }
}
ASSERT(SIZEOF(.data) == 0 && SIZEOF(.bss) == 0, "S2 display link carries writable link state")
ASSERT(__display_body_end <= 0xaece00, "S2 display body reaches its progress words")
