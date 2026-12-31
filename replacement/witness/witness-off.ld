/* The switch-off path (`src/off.rs`): its entries behind the bounded waits' code (witness-spin.ld), the rest in the
   free halves of K9's and K10's banks (k9-a.ld, k10-a.ld). */
ENTRY(xm1_off_fault)

MEMORY
{
  ENTRIES (rx) : ORIGIN = 0xb28600, LENGTH = 0x1f8
  TAILS (rx) : ORIGIN = 0xb287f8, LENGTH = 8
  BODY (rx) : ORIGIN = 0xb27800, LENGTH = 0x800
  CORE1 (rx) : ORIGIN = 0xb35800, LENGTH = 0x100
  TICKS (rx) : ORIGIN = 0xb26800, LENGTH = 0x800
}

/* The lamp code's stacks (witness-spin.ld). */
__off_core0_stack_top = 0xb29e00;
__off_core1_stack_top = 0xb2a000;

/* Core 1's witness (witness-core1.ld): the watch core 0's tick enters, and what follows its two compares. */
__off_watch = 0xb2a040;
__off_leaf_back = 0xb2ac5c;
__off_wait_back = 0xb2a0e4;

SECTIONS
{
  .entries :
  {
    KEEP(*(.text.xm1_off_entries))
    *(.text.xm1_off_entries.more)
    . = 0xb287e4;
    KEEP(*(.rodata.xm1_off_limits))
  } > ENTRIES
  .tails : { KEEP(*(.text.xm1_off_tails)) } > TAILS
  .core1 : { KEEP(*(.text.xm1_off_core1)) } > CORE1
  .ticks : { *(.text.xm1_off_ticks) *(.rodata.xm1_off_ticks) . = ALIGN(4); } > TICKS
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
ASSERT(xm1_off_watched_tick == 0xb35800 && xm1_off_core1_leaf == 0xb3580c && xm1_off_core1_wait == 0xb35828, "a core 1 hook moved")
ASSERT(XM1_OFF_LIMITS == 0xb287e4 && SIZEOF(.entries) == 0x1f8, "the limits moved")
ASSERT(SIZEOF(.forbidden) == 0, "writable data present")
