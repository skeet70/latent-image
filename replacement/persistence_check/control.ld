/* The persistence-check controls at the bank's image base; control-far.ld moves them out of
   branch range of the writers so the linker adds veneers. */
INCLUDE control-imports.ld
SECTIONS
{
  . = 0x00aca400;
  .text : { *(.text*) }
  .rodata : { *(.rodata*) }
  .data : { *(.data*) }
  .bss : { *(.bss*) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) }
}
