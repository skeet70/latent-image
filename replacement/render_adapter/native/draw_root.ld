ENTRY(owned_draw_root)
rb_call_draw_root_prepare = 0x01166200;
SECTIONS
{
    . = 0x01800000;
    .text : { *(.text.owned_draw_root) *(.text*) }
    .rodata : { *(.rodata*) }
    .data : { *(.data*) }
    .bss : { *(.bss*) *(COMMON) }
    /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.comment*) }
}
