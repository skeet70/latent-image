/* K5 loader B: each wait helper an entry stub at its stock address over the retired runs, filled with udf: arm and
   release, then forced release and both enqueues. The delay callback 0xd45f4 and forced-release core 0xd46bc between
   them are K7b's.
   `harness` holds the bodies where the native harness maps them. It is not a placement: a stage reads `.bank` and
   `*_bank_start`, which this link does not define. */
ENTRY(xm1_helper_release)

MEMORY {
  helper_low (rx) : ORIGIN = 0xd44a4, LENGTH = 0x150
  helper_high (rx) : ORIGIN = 0xd4704, LENGTH = 0x27c
  harness (rx) : ORIGIN = 0xbd8000, LENGTH = 0x1000
}

INCLUDE k5-b-seams.ld

SECTIONS {
  .helper_low : {
    KEEP(*(.text.helper_arm))
    __helper_arm_end = .;
    . = 0xd4528; KEEP(*(.text.helper_release))
    __helper_release_end = .;
    . = 0xd45f4;
  } > helper_low =0xf000f0e7
  .helper_high : {
    KEEP(*(.text.helper_forced))
    __helper_forced_end = .;
    . = 0xd47c0; KEEP(*(.text.helper_enqueue))
    __helper_enqueue_end = .;
    . = 0xd48a4; KEEP(*(.text.helper_timed_enqueue))
    __helper_timed_enqueue_end = .;
    . = 0xd4980;
  } > helper_high =0xf000f0e7
  .harness : {
    __k5_harness_start = .;
    *(.text .text.*)
    *(.rodata .rodata.*)
    __k5_harness_end = .;
  } > harness =0xf000f0e7
  .forbidden (NOLOAD) : { *(.data .data.* .bss .bss.* COMMON) } > harness
  .ARM.attributes 0 : { *(.ARM.attributes) }
  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx .ARM.exidx.* .ARM.extab .ARM.extab.* .comment .note .note.*) }
}

ASSERT(xm1_helper_arm == 0xd44a4, "arm entry moved")
ASSERT(__helper_arm_end <= 0xd4528, "arm stub exceeds its stock extent")
ASSERT(xm1_helper_release == 0xd4528, "release entry moved")
ASSERT(__helper_release_end <= 0xd45f4, "release stub exceeds its stock extent")
ASSERT(xm1_helper_forced == 0xd4704, "forced release entry moved")
ASSERT(__helper_forced_end <= 0xd47c0, "forced release stub exceeds its stock extent")
ASSERT(xm1_helper_enqueue == 0xd47c0, "enqueue entry moved")
ASSERT(__helper_enqueue_end <= 0xd48a4, "enqueue stub exceeds its stock extent")
ASSERT(xm1_helper_timed_enqueue == 0xd48a4, "timed enqueue entry moved")
ASSERT(__helper_timed_enqueue_end <= 0xd4980, "timed enqueue stub exceeds its stock extent")
ASSERT(SIZEOF(.forbidden) == 0, "writable data present")
