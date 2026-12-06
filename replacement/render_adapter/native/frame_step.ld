ENTRY(rb_render_frame_entry)
xm1_kernel_critical_enter = 0x007235d8;
xm1_kernel_critical_exit = 0x007236b0;
rb_render_stock_6c7318 = 0x006c7318;
rb_render_stock_6d7f30 = 0x006d7f30;
SECTIONS
{
    . = 0x01800000;
    .text : { *(.text.rb_render_frame_entry) *(.text*) }
    .rodata : { *(.rodata*) }
    . = ALIGN(16);
    __frame_state_start = .;
    .data : { *(.data.rb_render_frame_record) *(.data*) *(.bss*) *(COMMON) }
    __frame_state_end = .;
    /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.comment*) }
}
