/* K7c loader A: `+0x0` and `+0x4` each a branch at its stock entry over a run filled with udf, and both bodies in the
   fixed bank at K7c's base, after K7b's. One output section per run, then the bank. */
ENTRY(xm1_k7c_task_create)

MEMORY {
  records (rx) : ORIGIN = 0x4d094, LENGTH = 0x214
  bank (rx) : ORIGIN = 0xb23000, LENGTH = 0x1000
}

xm1_task_mask_save = 0x42560;
xm1_task_mask_restore = 0x42568;

SECTIONS {
  .records : {
    KEEP(*(.text.k7c_create_entry))
    __create_entry_end = .;
    . = 0x4d1a4; KEEP(*(.text.k7c_delete_entry))
    __delete_entry_end = .;
    . = 0x4d2a8;
  } > records =0xf000f0e7
  .bank : {
    __k7c_bank_start = .;
    KEEP(*(.text.k7c_create_body))
    KEEP(*(.text.k7c_delete_body))
    *(.text .text.*)
    *(.rodata .rodata.*)
    __k7c_bank_end = .;
  } > bank =0xf000f0e7
  .forbidden (NOLOAD) : { *(.data .data.* .bss .bss.* COMMON) } > bank
  .ARM.attributes 0 : { *(.ARM.attributes) }
  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx .ARM.exidx.* .ARM.extab .ARM.extab.* .comment .note .note.*) }
}

ASSERT(xm1_k7c_task_create == 0x4d094 && __create_entry_end <= 0x4d1a4, "+0x0 leaves its stock extent")
ASSERT(xm1_k7c_task_delete == 0x4d1a4 && __delete_entry_end <= 0x4d2a8, "+0x4 leaves its stock extent")
ASSERT(xm1_k7c_task_create_body == 0xb23000, "the create body moved off the bank base")
ASSERT(__k7c_bank_end <= 0xb24000, "the K7c bank body exceeds its 4 KiB")
ASSERT(SIZEOF(.forbidden) == 0, "writable data present")
