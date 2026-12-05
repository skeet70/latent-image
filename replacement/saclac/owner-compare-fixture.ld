stock = 0x4000;
OWNER_END = ADDR(.owner) + SIZEOF(.owner);
EXTERN(initialize_alias)
EXTERN(OWNER READY TARGET OTHER)
SECTIONS {
  . = base;
  .text : { *(.text .text.*) }
  .rodata : { *(.rodata .rodata.*) }
  .owner : { KEEP(*(.owner)) }
  .readiness : { KEEP(*(.readiness)) }
}
