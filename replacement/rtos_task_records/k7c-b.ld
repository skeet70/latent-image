/* K7c loader B: `+0x0` and `+0x4` each a branch at its stock entry over a run filled with udf.
   `bank` holds the bodies, in domain B's bank. */
ENTRY(xm1_k7c_task_create)

MEMORY {
  records (rx) : ORIGIN = 0xdd054, LENGTH = 0x218
  /* A native control longer than its unit's run gives its own. */
  bank (rx) : ORIGIN = DEFINED(__control_bank) ? __control_bank : 0xb346e0, LENGTH = DEFINED(__control_bank) ? 0x3000 : 0x4f0
}

xm1_task_mask_save = 0xd2560;
xm1_task_mask_restore = 0xd2568;

SECTIONS {
  .records : {
    KEEP(*(.text.k7c_create_entry))
    __create_entry_end = .;
    . = 0xdd168; KEEP(*(.text.k7c_delete_entry))
    __delete_entry_end = .;
    . = 0xdd26c;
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

ASSERT(xm1_k7c_task_create == 0xdd054 && __create_entry_end <= 0xdd168, "+0x0 leaves its stock extent")
ASSERT(xm1_k7c_task_delete == 0xdd168 && __delete_entry_end <= 0xdd26c, "+0x4 leaves its stock extent")
ASSERT(xm1_k7c_task_create_body == ORIGIN(bank), "the create body moved off the bank's base")
ASSERT(__k7c_bank_end <= ORIGIN(bank) + LENGTH(bank), "the K7c body leaves its run")
ASSERT(SIZEOF(.forbidden) == 0, "writable data present")
