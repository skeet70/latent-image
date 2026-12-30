ENTRY(xm1_rt_fill_u32)

xm1_stock_idiv0 = 0x43614;

SECTIONS {
  .strings 0x721b04 : {
    KEEP(*(.text.copy_end))
    . = 0x721b40;
    KEEP(*(.text.copy_padded))
    . = 0x721bac;
    KEEP(*(.text.append))
    . = 0x721bdc;
    KEEP(*(.text.append_bounded))
    . = 0x721c64;
    KEEP(*(.text.compare))
    . = 0x721cb8;
    KEEP(*(.text.equal))
    . = 0x721cd0;
    KEEP(*(.text.starts_with))
    . = 0x721d58;
    KEEP(*(.text.ascii_upper))
    . = 0x721d78;
    KEEP(*(.text.equal_ignoring_case))
    . = 0x721dd4;
    KEEP(*(.text.ascii_lower))
    . = 0x721df4;
    KEEP(*(.text.compare_bounded))
    . = 0x721e8c;
    KEEP(*(.text.compare_bounded_ignoring_case))
    . = 0x721f30;
    KEEP(*(.text.length))
    . = 0x721f6c;
    KEEP(*(.text.find_first))
    . = 0x721fc0;
    KEEP(*(.text.find_last))
    . = 0x722004;
    KEEP(*(.text.find_string))
    . = 0x722054;
    KEEP(*(.text.copy_bytes))
    . = 0x722178;
    KEEP(*(.text.fill_u16))
    . = 0x7221a0;
    KEEP(*(.text.fill_u32))
    . = 0x7221c8;
    KEEP(*(.text.fill_bytes))
    . = 0x722218;
    KEEP(*(.text.format_decimal))
    . = 0x72232c;
    KEEP(*(.text.compare_bytes))
    . = 0x7223e4;
  } =0xf000f0e7
  .strings16 0x722954 : {
    KEEP(*(.text.copy_end16))
    . = 0x722990;
    KEEP(*(.text.append16))
    . = 0x7229c0;
    KEEP(*(.text.compare16))
    . = 0x722a14;
    KEEP(*(.text.length16))
    . = 0x722a50;
    KEEP(*(.text.copy_padded16))
    . = 0x722abc;
  } =0xf000f0e7
  .divide32 0x89aa90 : {
    KEEP(*(.text.idiv))
    . = 0x89aba8;
    KEEP(*(.text.idiv_by_zero))
    . = 0x89abb8;
    KEEP(*(.text.idivmod))
    . = 0x89abd8;
  } =0xf000f0e7
  .divide64 0x89be8c : {
    KEEP(*(.text.ldivmod))
    . = 0x89bed0;
    KEEP(*(.text.uldivmod))
    . = 0x89bf0c;
    . = 0x89bf50;
    KEEP(*(.text.uldivmod_by_zero))
    . = 0x89bf94;
    KEEP(*(.text.ldivmod_nonzero))
    . = 0x89c484;
    KEEP(*(.text.uldivmod_long))
    . = 0x89c950;
  } =0xf000f0e7
  .forbidden (NOLOAD) : { *(.text .text.* .rodata .rodata.* .data .data.* .bss .bss.* COMMON) }
  .ARM.attributes 0 : { *(.ARM.attributes) }
  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx .ARM.exidx.* .ARM.extab .ARM.extab.* .comment .note .note.*) }
}

ASSERT(xm1_rt_string_copy_end == 0x721b04 && xm1_rt_string_copy_padded == 0x721b40 && xm1_rt_string_append == 0x721bac
  && xm1_rt_string_append_bounded == 0x721bdc && xm1_rt_string_compare == 0x721c64 && xm1_rt_string_equal == 0x721cb8
  && xm1_rt_string_starts_with == 0x721cd0 && xm1_rt_ascii_upper == 0x721d58
  && xm1_rt_string_equal_ignoring_case == 0x721d78 && xm1_rt_ascii_lower == 0x721dd4
  && xm1_rt_string_compare_bounded == 0x721df4 && xm1_rt_string_compare_bounded_ignoring_case == 0x721e8c
  && xm1_rt_string_length == 0x721f30 && xm1_rt_string_find_first == 0x721f6c && xm1_rt_string_find_last == 0x721fc0
  && xm1_rt_string_find_string == 0x722004, "a string entry moved")
ASSERT(xm1_rt_copy_bytes == 0x722054 && xm1_rt_fill_u16 == 0x722178 && xm1_rt_fill_u32 == 0x7221a0
  && xm1_rt_fill_bytes == 0x7221c8 && xm1_rt_format_decimal == 0x722218 && xm1_rt_compare_bytes == 0x72232c,
  "a memory entry moved")
ASSERT(xm1_rt_string16_copy_end == 0x722954 && xm1_rt_string16_append == 0x722990 && xm1_rt_string16_compare == 0x7229c0
  && xm1_rt_string16_length == 0x722a14 && xm1_rt_string16_copy_padded == 0x722a50, "a halfword-string entry moved")
ASSERT(xm1_rt_idiv == 0x89aa90 && xm1_rt_idivmod == 0x89abb8 && xm1_rt_ldivmod == 0x89be8c
  && xm1_rt_uldivmod == 0x89bed0, "a divide entry moved")
ASSERT(SIZEOF(.forbidden) == 0, "unplaced code or data")
