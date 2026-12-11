/* The panic-gate fixture image: code and data at the fixed image's base; never loaded. */
ENTRY(fixture_entry)
SECTIONS
{
  . = 0x00aca420;
  .text : { *(.text .text.*) }
  .rodata : { *(.rodata .rodata.*) }
  .data : { *(.data .data.*) }
  .bss (NOLOAD) : { *(.bss .bss.* COMMON) }
}
