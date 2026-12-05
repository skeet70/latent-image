ENTRY(rb_render_present)
SECTIONS
{
    . = 0x01800000;
    .text : { *(.text.rb_render_present) *(.text*) }
    .rodata : { *(.rodata*) }
    .data : { *(.data*) }
    .bss : { *(.bss*) *(COMMON) }
    /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.comment*) }
}
