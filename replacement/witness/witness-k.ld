/* The K form: code in the fixed bank above the two state blocks (xm1_trace_wire::witness_progress), its word tables in
   the second bank after the bounded waits (witness-spin.ld). */
ENTRY(xm1_witness_tick_a)

MEMORY
{
  BANK (rx) : ORIGIN = 0xb25000, LENGTH = 0x1000
  TABLES (r) : ORIGIN = 0xb29800, LENGTH = 0x400
}

SECTIONS
{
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

  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.comment) *(.debug*) }
}

ASSERT(__witness_start == 0xb25000, "witness bank moved")
ASSERT(__witness_end <= 0xb26000, "witness bank overflows")
