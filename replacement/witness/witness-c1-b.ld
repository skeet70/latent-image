/* C1T loader B: the witness in seven retired udf fill runs of the C1 loader (byte-read on 4c327e30). Input
   sections spill from one run to the next under --enable-non-contiguous-regions. W2 (956 B) fits only FILL0, FILL1
   and FILL4, so FILL0 names it. */
ENTRY(xm1_witness_fault_b)

MEMORY
{
  FILL0 (rx) : ORIGIN = 0xda530, LENGTH = 0xda980 - 0xda530
  FILL1 (rx) : ORIGIN = 0xd9ef0, LENGTH = 0xda2b0 - 0xd9ef0
  FILL2 (rx) : ORIGIN = 0xd8af4, LENGTH = 0xd8e9c - 0xd8af4
  FILL3 (rx) : ORIGIN = 0xd8fbc, LENGTH = 0xd92c8 - 0xd8fbc
  FILL4 (rx) : ORIGIN = 0xd2bd8, LENGTH = 0xd3008 - 0xd2bd8
  FILL5 (rx) : ORIGIN = 0xd54b4, LENGTH = 0xd57ec - 0xd54b4
  FILL6 (rx) : ORIGIN = 0xd57f0, LENGTH = 0xd5b00 - 0xd57f0
}

SECTIONS
{
  /DISCARD/ : { *(.text.xm1_witness_tick_a) *(.text.xm1_witness_fault_a) }
  .fill0 : ALIGN(4)
  {
    __witness_fill0_start = .;
    KEEP(*(.text.xm1_witness_fault_b))
    KEEP(*(.text.xm1_witness_tick_b))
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

xm1_witness_log_b = 0xd1668;
/* W2's stack: the top 256 B of the panic thunk run [0xd96dc,0xd9aac), through the loader window's uncached alias. */
xm1_witness_stack_b = 0x400d9aa8;

ASSERT(__witness_fill0_start == 0xda530, "C1T B witness entry moved")
