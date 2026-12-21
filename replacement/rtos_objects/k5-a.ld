/* K5 loader A: each wait helper an entry stub at its stock address over the retired runs, filled with udf, and the
   bodies in the fixed bank. One output section per run: arm and release, then forced release and both enqueues.
   The delay callback 0x44634 and forced-release core 0x446fc between them stay stock. */
ENTRY(xm1_helper_release)

MEMORY {
  helper_low (rx) : ORIGIN = 0x444e4, LENGTH = 0x150
  helper_high (rx) : ORIGIN = 0x44744, LENGTH = 0x27c
  bank (rx) : ORIGIN = 0xb1f000, LENGTH = 0x1000
}

INCLUDE k5-a-seams.ld

SECTIONS {
  .helper_low : {
    KEEP(*(.text.helper_arm))
    __helper_arm_end = .;
    . = 0x44568; KEEP(*(.text.helper_release))
    __helper_release_end = .;
    . = 0x44634;
  } > helper_low =0xf000f0e7
  .helper_high : {
    KEEP(*(.text.helper_forced))
    __helper_forced_end = .;
    . = 0x44800; KEEP(*(.text.helper_enqueue))
    __helper_enqueue_end = .;
    . = 0x448e4; KEEP(*(.text.helper_timed_enqueue))
    __helper_timed_enqueue_end = .;
    . = 0x449c0;
  } > helper_high =0xf000f0e7
  .bank : {
    __k5_bank_start = .;
    *(.text .text.*)
    *(.rodata .rodata.*)
    __k5_bank_end = .;
  } > bank =0xf000f0e7
  .forbidden (NOLOAD) : { *(.data .data.* .bss .bss.* COMMON) } > bank
  .ARM.attributes 0 : { *(.ARM.attributes) }
  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx .ARM.exidx.* .ARM.extab .ARM.extab.* .comment .note .note.*) }
}

ASSERT(xm1_helper_arm == 0x444e4, "arm entry moved")
ASSERT(__helper_arm_end <= 0x44568, "arm stub exceeds its stock extent")
ASSERT(xm1_helper_release == 0x44568, "release entry moved")
ASSERT(__helper_release_end <= 0x44634, "release stub exceeds its stock extent")
ASSERT(xm1_helper_forced == 0x44744, "forced release entry moved")
ASSERT(__helper_forced_end <= 0x44800, "forced release stub exceeds its stock extent")
ASSERT(xm1_helper_enqueue == 0x44800, "enqueue entry moved")
ASSERT(__helper_enqueue_end <= 0x448e4, "enqueue stub exceeds its stock extent")
ASSERT(xm1_helper_timed_enqueue == 0x448e4, "timed enqueue entry moved")
ASSERT(__helper_timed_enqueue_end <= 0x449c0, "timed enqueue stub exceeds its stock extent")
ASSERT(SIZEOF(.forbidden) == 0, "writable data present")
