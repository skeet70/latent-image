/* The K form: every entry in the fixed bank above the two state blocks (xm1_trace_wire::witness_progress). */
ENTRY(xm1_witness_tick_a)

MEMORY
{
  BANK (rx) : ORIGIN = 0xb24200, LENGTH = 0x1200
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
    *(.rodata .rodata.*)
    . = ALIGN(4);
    __witness_end = .;
  } > BANK

  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.comment) *(.debug*) }
}

xm1_witness_log_a = 0x41668;
xm1_witness_log_b = 0xd1668;

ASSERT(__witness_start == 0xb24200, "witness bank moved")
ASSERT(__witness_end <= 0xb25400, "witness bank overflows")
