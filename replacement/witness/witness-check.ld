/* The K form with the runtime-helper check: the leaf in its bank and its tables where witness-k.ld puts them, the check's
   leaf side and core 0's rows in the second bank between the bounded waits and the tables, core 1's rows and code in loader
   A's retired fill, and the two task entries. */
ENTRY(xm1_witness_tick_a)

MEMORY
{
  CORE1_ROWS (r) : ORIGIN = 0x49f30, LENGTH = 0x3c0
  CORE1_CODE (rx) : ORIGIN = 0x4a570, LENGTH = 0x44c
  IDLE_HOOK (rx) : ORIGIN = 0x69cbf0, LENGTH = 4
  MEDIA_HOOK (rx) : ORIGIN = 0x71fe7c, LENGTH = 4
  BANK (rx) : ORIGIN = 0xb25000, LENGTH = 0x1000
  CHECK (rx) : ORIGIN = 0xb28800, LENGTH = 0xf80
  TABLES (r) : ORIGIN = 0xb29800, LENGTH = 0x400
}

/* The idle task after the push its hook replaces, and the owned media task `0x71fe7c` branched to. */
xm1_idle_resume = 0x69cbf4;
xm1_media_task = 0xae0000;
xm1_thumb_probe = 0xb29780;

SECTIONS
{
  .check_core1_rows : ALIGN(4) { *(.rodata.check_core1) . = ALIGN(4); } > CORE1_ROWS
  .check_core1 : ALIGN(4) { KEEP(*(.text.check_core1)) } > CORE1_CODE
  .idle_hook : { KEEP(*(.text.check_idle_hook)) } > IDLE_HOOK
  .media_hook : { KEEP(*(.text.check_media_hook)) } > MEDIA_HOOK
  .check : ALIGN(4)
  {
    KEEP(*(.text.check_entry))
    *(.text.check)
    *(.rodata.check)
    . = ALIGN(4);
  } > CHECK
  .bank : ALIGN(4)
  {
    __witness_start = .;
    KEEP(*(.text.xm1_witness_tick_a))
    KEEP(*(.text.xm1_witness_tick_b))
    KEEP(*(.text.xm1_witness_fault_a))
    KEEP(*(.text.xm1_witness_fault_b))
    *(.text .text.*)
    . = ALIGN(4);
    __witness_end = .;
    . = __witness_start + 0xffc;
    KEEP(*(.unit_bits))
  } > BANK = 0
  .tables : ALIGN(4)
  {
    *(.rodata .rodata.*)
    . = ALIGN(4);
    __witness_tables_end = .;
  } > TABLES
  .forbidden (NOLOAD) : { *(.data .data.* .bss .bss.* COMMON) } > TABLES

  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.comment) *(.debug*) }
}

ASSERT(xm1_witness_tick_a == 0xb25000 && xm1_witness_fault_a == 0xb2501c, "an entry the parent's hooks name moved")
ASSERT(xm1_check_media == 0xb28800 && xm1_check_idle == 0x4a570, "a check entry moved")
ASSERT(SIZEOF(.idle_hook) == 4 && SIZEOF(.media_hook) == 4, "a hook is not one word")
ASSERT(SIZEOF(.forbidden) == 0, "writable data present")
