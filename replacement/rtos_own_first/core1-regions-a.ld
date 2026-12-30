/* Core1Regions passenger over K6 loader A: the hook word replaces K6's `xm1_k6_core_index` first word 0x411d0, and
   the passenger fills K2's retired run after the data-queue send veneer, [0x48ffc,0x49308). */
ENTRY(xm1_core1_regions)

MEMORY {
  hook (rx) : ORIGIN = 0x411d0, LENGTH = 0x4
  passenger (rx) : ORIGIN = 0x48ffc, LENGTH = 0x30c
}

SECTIONS {
  .hook : { KEEP(*(.text.core1_regions_hook)) } > hook
  .passenger : {
    KEEP(*(.text.core1_regions))
    __passenger_end = .;
    . = 0x49308;
  } > passenger =0xf000f0e7
  .forbidden (NOLOAD) : { *(.text .text.* .rodata .rodata.* .data .data.* .bss .bss.* COMMON) } > passenger
  .ARM.attributes 0 : { *(.ARM.attributes) }
  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx .ARM.exidx.* .ARM.extab .ARM.extab.* .comment .note .note.*) }
}

ASSERT(xm1_core1_regions_hook == 0x411d0 && SIZEOF(.hook) == 4, "the hook is not K6's core-index first word")
ASSERT(xm1_core1_regions == 0x48ffc && __passenger_end <= 0x49308, "the passenger leaves K2's retired run")
ASSERT(SIZEOF(.forbidden) == 0, "unplaced code, rodata or writable data")
