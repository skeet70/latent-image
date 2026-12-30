ENTRY(xm1_rt_loader_copy)

xm1_stock_div0 = 0x43614;

SECTIONS {
  .memory 0x43550 : {
    KEEP(*(.text.fill))
    . = 0x4357c;
    KEEP(*(.text.copy))
    . = 0x435ac;
    KEEP(*(.text.compare))
    . = 0x435e0;
    KEEP(*(.text.copy_bytes))
    KEEP(*(.text.copy_tail))
    . = 0x43604;
  } =0xf000f0e7
  .divide 0x4d978 : {
    KEEP(*(.text.uidiv))
    KEEP(*(.text.uidiv_by_zero))
    . = 0x4da6c;
    KEEP(*(.text.uidivmod))
    . = 0x4da8c;
  } =0xf000f0e7
  .forbidden (NOLOAD) : { *(.text .text.* .rodata .rodata.* .data .data.* .bss .bss.* COMMON) }
  .ARM.attributes 0 : { *(.ARM.attributes) }
  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx .ARM.exidx.* .ARM.extab .ARM.extab.* .comment .note .note.*) }
}

ASSERT(xm1_rt_loader_fill == 0x43550 && xm1_rt_loader_copy == 0x4357c && xm1_rt_loader_compare == 0x435ac
  && xm1_rt_loader_uidiv == 0x4d978 && xm1_rt_loader_uidivmod == 0x4da6c, "a loader A entry moved")
ASSERT(SIZEOF(.forbidden) == 0, "unplaced code or data")
