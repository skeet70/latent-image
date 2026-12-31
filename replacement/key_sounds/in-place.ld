/* The answer over stock's request for a sound, `[0x6e62a0, 0x6e62dc)`. */
ENTRY(xm1_key_sounds_request)

MEMORY { REQUEST (rx) : ORIGIN = 0x6e62a0, LENGTH = 0x6e62dc - 0x6e62a0 }

SECTIONS
{
  .request : { KEEP(*(.text.xm1_key_sounds_request)) *(.text .text.* .rodata .rodata.*) } > REQUEST
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > REQUEST
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(xm1_key_sounds_request == 0x6e62a0, "the request moved")
ASSERT(SIZEOF(.forbidden) == 0, "writable data")
