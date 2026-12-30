/* The switch-off path (`src/off.rs`): its entries behind the bounded waits' code (witness-spin.ld), the rest in the free half
   of K10's bank (k10-a.ld). */
ENTRY(xm1_off_fault)

MEMORY
{
  ENTRIES (rx) : ORIGIN = 0xb28600, LENGTH = 0x1f8
  TAILS (rx) : ORIGIN = 0xb287f8, LENGTH = 8
  BODY (rx) : ORIGIN = 0xb27800, LENGTH = 0x800
}

/* The lamp code's stacks (witness-spin.ld). */
__off_core0_stack_top = 0xb29e00;
__off_core1_stack_top = 0xb2a000;

SECTIONS
{
  .entries :
  {
    KEEP(*(.text.xm1_off_entries))
    . = ALIGN(4);
  } > ENTRIES
  .tails : { KEEP(*(.text.xm1_off_tails)) } > TAILS
  .body :
  {
    *(.text .text.*)
    *(.rodata .rodata.*)
    . = ALIGN(4);
  } > BODY
  .forbidden (NOLOAD) : { *(.data .data.* .bss .bss.* COMMON) } > BODY

  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.comment) *(.debug*) }
}

ASSERT(xm1_off_fault == 0xb28600 && xm1_off_tick == 0xb28604 && xm1_off_panic == 0xb28608, "an entry moved")
ASSERT(xm1_off_test == 0xb2860c && xm1_off_core0_stopped == 0xb28610, "an entry moved")
ASSERT(xm1_off_fault_tail == 0xb287f8 && xm1_off_tick_tail == 0xb287fc, "a tail moved")
ASSERT(SIZEOF(.forbidden) == 0, "writable data present")
