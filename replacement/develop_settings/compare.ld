/* A free window beside the development candidate's at 0x07000000. */
ENTRY(xm1_compare_develop_record)

xm1_stock_pool_free = 0xe47188;

SECTIONS
{
  . = 0x07300000;
  .text : { KEEP(*(.text.xm1_compare_develop_record)) *(.text .text.*) *(.rodata .rodata.*) }
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(SIZEOF(.forbidden) == 0, "writable data")
