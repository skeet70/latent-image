ENTRY(xm1_rt_loader_copy)

xm1_stock_div0 = 0xd3614;

SECTIONS {
  .memory 0xd3550 : {
    KEEP(*(.text.fill))
    . = 0xd357c;
    KEEP(*(.text.copy))
    . = 0xd35ac;
    KEEP(*(.text.compare))
    . = 0xd35e0;
    KEEP(*(.text.copy_bytes))
    KEEP(*(.text.copy_tail))
    . = 0xd3604;
  } =0xf000f0e7
  .divide 0xdd93c : {
    KEEP(*(.text.uidiv))
    KEEP(*(.text.uidiv_by_zero))
    . = 0xdda30;
    KEEP(*(.text.uidivmod))
    . = 0xdda50;
  } =0xf000f0e7
  .forbidden (NOLOAD) : { *(.text .text.* .rodata .rodata.* .data .data.* .bss .bss.* COMMON) }
  .ARM.attributes 0 : { *(.ARM.attributes) }
  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx .ARM.exidx.* .ARM.extab .ARM.extab.* .comment .note .note.*) }
}

ASSERT(xm1_rt_loader_fill == 0xd3550 && xm1_rt_loader_copy == 0xd357c && xm1_rt_loader_compare == 0xd35ac
  && xm1_rt_loader_uidiv == 0xdd93c && xm1_rt_loader_uidivmod == 0xdda30, "a loader B entry moved")
ASSERT(SIZEOF(.forbidden) == 0, "unplaced code or data")
