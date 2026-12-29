/* C1T loader A: the witness in seven retired udf fill runs of the C1 loader (byte-read on 4c327e30). Input
   sections spill from one run to the next under --enable-non-contiguous-regions. W2 (956 B) fits only FILL0 and FILL1,
   so FILL0 names it. */
ENTRY(xm1_witness_tick_a)

MEMORY
{
  FILL0 (rx) : ORIGIN = 0x4a570, LENGTH = 0x4a9c0 - 0x4a570
  FILL1 (rx) : ORIGIN = 0x49f30, LENGTH = 0x4a2f0 - 0x49f30
  FILL2 (rx) : ORIGIN = 0x48b34, LENGTH = 0x48edc - 0x48b34
  FILL3 (rx) : ORIGIN = 0x48ffc, LENGTH = 0x49308 - 0x48ffc
  FILL4 (rx) : ORIGIN = 0x4aa48, LENGTH = 0x4ad48 - 0x4aa48
  FILL5 (rx) : ORIGIN = 0x454f4, LENGTH = 0x4582c - 0x454f4
  FILL6 (rx) : ORIGIN = 0x45830, LENGTH = 0x45b40 - 0x45830
}

SECTIONS
{
  /DISCARD/ : { *(.text.xm1_witness_tick_b) *(.text.xm1_witness_fault_b) }
  .fill0 : ALIGN(4)
  {
    __witness_fill0_start = .;
    KEEP(*(.text.xm1_witness_tick_a))
    KEEP(*(.text.xm1_witness_fault_a))
    KEEP(*(.text.xm1_witness_fault))
    *(.text .text.*)
    *(.rodata .rodata.*)
    . = ALIGN(4);
    __witness_fill0_end = .;
  } > FILL0
  .fill1 : ALIGN(4)
  {
    __witness_fill1_start = .;
    *(.text .text.*)
    *(.rodata .rodata.*)
    . = ALIGN(4);
    __witness_fill1_end = .;
  } > FILL1
  .fill2 : ALIGN(4)
  {
    __witness_fill2_start = .;
    *(.text .text.*)
    *(.rodata .rodata.*)
    . = ALIGN(4);
    __witness_fill2_end = .;
  } > FILL2
  .fill3 : ALIGN(4)
  {
    __witness_fill3_start = .;
    *(.text .text.*)
    *(.rodata .rodata.*)
    . = ALIGN(4);
    __witness_fill3_end = .;
  } > FILL3
  .fill4 : ALIGN(4) { *(.text .text.*) *(.rodata .rodata.*) . = ALIGN(4); } > FILL4
  .fill5 : ALIGN(4) { *(.text .text.*) *(.rodata .rodata.*) . = ALIGN(4); } > FILL5
  .fill6 : ALIGN(4) { *(.text .text.*) *(.rodata .rodata.*) . = ALIGN(4); } > FILL6

  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.comment) *(.debug*) }
}

xm1_witness_log_a = 0x41668;
/* W2's stack: the top 256 B of the panic thunk run [0x4971c,0x49aec), through the loader window's uncached alias. */
xm1_witness_stack_a = 0x40049ae8;

ASSERT(__witness_fill0_start == 0x4a570, "C1T A witness entry moved")
