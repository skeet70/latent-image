/* C1T loader B: core 1's failover leaf and W2 in the retired fill [0xda530, 0xda980). */
ENTRY(xm1_witness_fault_b)

MEMORY
{
  FILL (rx) : ORIGIN = 0xda530, LENGTH = 0x450
}

SECTIONS
{
  /DISCARD/ : { *(.text.xm1_witness_tick_a) *(.text.xm1_witness_fault_a) }
  .fill : ALIGN(4)
  {
    __witness_start = .;
    KEEP(*(.text.xm1_witness_fault_b))
    KEEP(*(.text.xm1_witness_tick_b))
    *(.text .text.*)
    *(.rodata .rodata.*)
    . = ALIGN(4);
    __witness_end = .;
  } > FILL

  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.comment) *(.debug*) }
}

xm1_witness_log_b = 0xd1668;

ASSERT(__witness_start == 0xda530, "C1T B witness moved")
ASSERT(__witness_end <= 0xda980, "C1T B witness overflows its fill")
