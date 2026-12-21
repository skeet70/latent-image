/* C1T loader A: the core-0 tick leaf and W2 in the retired fill [0x4a570, 0x4a9c0). */
ENTRY(xm1_witness_tick_a)

MEMORY
{
  FILL (rx) : ORIGIN = 0x4a570, LENGTH = 0x450
}

SECTIONS
{
  /DISCARD/ : { *(.text.xm1_witness_tick_b) *(.text.xm1_witness_fault_b) }
  .fill : ALIGN(4)
  {
    __witness_start = .;
    KEEP(*(.text.xm1_witness_tick_a))
    KEEP(*(.text.xm1_witness_fault_a))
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

xm1_witness_log_a = 0x41668;

ASSERT(__witness_start == 0x4a570, "C1T A witness moved")
ASSERT(__witness_end <= 0x4a9c0, "C1T A witness overflows its fill")
