/* The bounded waits: the stubs and their lamp code in the witness's second bank, the patched back-edges at their stock
   addresses, and the gate that keeps core 1 on image 4's stock loop until its region read has matched, in K2's retired
   run after the stack-guard thunk. Core 1's armed step links here too; its gate and hook are a stage of their own,
   the last. */
ENTRY(xm1_spin_vector)

MEMORY
{
  VECTOR (rx) : ORIGIN = 0x40288, LENGTH = 4
  VECTOR_CORE0 (rx) : ORIGIN = 0x4029c, LENGTH = 4
  VECTOR_CLAIM (rx) : ORIGIN = 0x402bc, LENGTH = 4
  GATE (rx) : ORIGIN = 0x4b434, LENGTH = 0x14
  STEP_GATE (rx) : ORIGIN = 0x4b500, LENGTH = 0x18
  STEP_HOOK (rx) : ORIGIN = 0xd0b58, LENGTH = 4
  CRITICAL (rx) : ORIGIN = 0x723690, LENGTH = 4
  BANK (rx) : ORIGIN = 0xb28000, LENGTH = 0x800
}

/* The stock loop heads each site returns to, and the owned acquire's (k9-a.ld). */
xm1_spin_head_vector = 0x40258;
xm1_spin_head_vector_claim = 0x402a0;
xm1_spin_head_critical = 0x723678;
xm1_spin_head_acquire = 0x439dc;
/* [0xb28800, 0xb29800) is the runtime-helper check's (witness-check.ld).
   [0xb29800, 0xb29c00) holds the K form's word tables (witness-k.ld).
   The lamp code's stacks: core 0's bounded wait [0xb29c00, 0xb29e00), and [0xb29e00, 0xb2a000) for core 1's witness. */
__spin_core0_stack_top = 0xb29e00;

SECTIONS
{
  .vector : { KEEP(*(.text.xm1_spin_site_vector)) } > VECTOR
  .vector_core0 : { KEEP(*(.text.xm1_spin_site_vector_core0)) } > VECTOR_CORE0
  .vector_claim : { KEEP(*(.text.xm1_spin_site_vector_claim)) } > VECTOR_CLAIM
  .gate : { KEEP(*(.text.xm1_spin_critical_gate)) } > GATE
  .step_gate : { KEEP(*(.text.xm1_witness_step_gate)) } > STEP_GATE
  .step_hook : { KEEP(*(.text.xm1_witness_step_hook)) } > STEP_HOOK
  .critical : { KEEP(*(.text.xm1_spin_site_critical)) } > CRITICAL
  .bank : ALIGN(4)
  {
    __spin_bank_start = .;
    KEEP(*(.text.xm1_spin_stubs))
    KEEP(*(.text.xm1_witness_step))
    *(.text .text.*)
    *(.rodata .rodata.*)
    . = ALIGN(4);
    __spin_bank_end = .;
  } > BANK
  .forbidden (NOLOAD) : { *(.data .data.* .bss .bss.* COMMON) } > BANK

  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.comment) *(.debug*) }
}

ASSERT(xm1_spin_vector == 0xb28000, "the vector stub moved")
ASSERT(xm1_spin_vector_claim == 0xb28008, "the vector claim stub moved")
ASSERT(xm1_spin_critical == 0xb28010, "the critical-pair stub moved")
ASSERT(xm1_spin_acquire == 0xb28018, "the acquire stub moved")
ASSERT(!DEFINED(xm1_spin_vector_wait) || xm1_spin_vector_wait == 0xb28020, "the called vector wait moved")
ASSERT(SIZEOF(.vector) == 4 && SIZEOF(.vector_core0) == 4 && SIZEOF(.vector_claim) == 4 && SIZEOF(.critical) == 4 && SIZEOF(.step_hook) == 4, "a patched back-edge is not one word")
ASSERT(SIZEOF(.gate) == 0x14, "the core-1 gate changed size")
ASSERT(SIZEOF(.forbidden) == 0, "writable data present")
