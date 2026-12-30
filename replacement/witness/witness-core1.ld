/* Core 1's witness (KD3a) at the bottom of domain B's bank: the tick leaf, W2 and the bounded waits, and core 0's watch on
   core 1, with the words that lead to them. The step gate's and the core gate's last words, in loader A's retired fill, and the park word KD2's lineage
   left in domain B's dispatcher take core 1 here. */
ENTRY(xm1_core1_tick)

MEMORY
{
  WATCH_HOOK (rx) : ORIGIN = 0x40b58, LENGTH = 4
  GATE_ARM (rx) : ORIGIN = 0x4b478, LENGTH = 4
  TICK_ARM (rx) : ORIGIN = 0x4b514, LENGTH = 4
  VECTOR_CORE0 (rx) : ORIGIN = 0xd0288, LENGTH = 4
  VECTOR (rx) : ORIGIN = 0xd029c, LENGTH = 4
  VECTOR_CLAIM (rx) : ORIGIN = 0xd02bc, LENGTH = 4
  DISPATCHER (rx) : ORIGIN = 0xd0cf4, LENGTH = 4
  ACQUIRE (rx) : ORIGIN = 0xd39b0, LENGTH = 4
  BANK (rx) : ORIGIN = 0xb2a000, LENGTH = 0x1c00
}

/* The stock loop heads each site returns to. */
xm1_core1_head_vector = 0xd0258;
xm1_core1_head_vector_claim = 0xd02a0;
xm1_core1_head_acquire = 0xd3998;
/* K9's acquire (k9-b.ld), which KD3b puts over stock's. */
xm1_core1_head_owned_acquire = 0xd3990;
/* Core 0's leaf (witness-check.ld). */
xm1_core0_leaf = 0xb25000;
/* The halves of the lamp code's stacks (witness-spin.ld). */
__core1_stack_top = 0xb2a000;
__spin_core0_stack_top = 0xb29e00;

SECTIONS
{
  .watch_hook : { KEEP(*(.text.xm1_core1_site_watch)) } > WATCH_HOOK
  .gate_arm : { KEEP(*(.text.xm1_core1_site_gate)) } > GATE_ARM
  .tick_arm : { KEEP(*(.text.xm1_core1_site_tick)) } > TICK_ARM
  .vector_core0 : { KEEP(*(.text.xm1_core1_site_vector_core0)) } > VECTOR_CORE0
  .vector : { KEEP(*(.text.xm1_core1_site_vector)) } > VECTOR
  .vector_claim : { KEEP(*(.text.xm1_core1_site_vector_claim)) } > VECTOR_CLAIM
  .dispatcher : { KEEP(*(.text.xm1_core1_site_dispatcher)) } > DISPATCHER
  .acquire : { KEEP(*(.text.xm1_core1_site_acquire)) } > ACQUIRE
  .bank : ALIGN(4)
  {
    __core1_bank_start = .;
    KEEP(*(.text.xm1_core1_entries))
    *(.text .text.*)
    *(.rodata .rodata.*)
    . = ALIGN(4);
    __core1_bank_end = .;
  } > BANK
  .forbidden (NOLOAD) : { *(.data .data.* .bss .bss.* COMMON) } > BANK

  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.comment) *(.debug*) *(.unit_bits) }
}

ASSERT(xm1_core1_tick == 0xb2a000 && xm1_core1_fault == 0xb2a00c, "an entry moved")
ASSERT(xm1_core1_wait_owned_acquire == 0xb2a038, "the wait K9's acquire names moved")
ASSERT(xm1_core0_watch == 0xb2a040, "core 0's tick entry moved")
ASSERT(SIZEOF(.watch_hook) == 4 && SIZEOF(.gate_arm) == 4 && SIZEOF(.tick_arm) == 4 && SIZEOF(.vector_core0) == 4 && SIZEOF(.vector) == 4 && SIZEOF(.vector_claim) == 4 && SIZEOF(.dispatcher) == 4 && SIZEOF(.acquire) == 4, "a patched word is not one word")
ASSERT(SIZEOF(.forbidden) == 0, "writable data present")
