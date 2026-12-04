stock = 0x4000;
EXTERN(initialize_alias)
EXTERN(OWNER READY TARGET OTHER)
SECTIONS {
  . = base;
  .text : { *(.text .text.*) }
  .rodata : { *(.rodata .rodata.*) }
  .owner : { KEEP(*(.owner)) }
  .readiness : { KEEP(*(.readiness)) }
}
