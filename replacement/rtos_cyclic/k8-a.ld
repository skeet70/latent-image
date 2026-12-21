/* K8 loader A: each cyclic entry a branch at its stock address over the stock runs, filled with udf, and the bodies
   in the fixed bank after K7c's. One output section per run: configure through stop, then create and delete. */
ENTRY(xm1_k8_expire)

MEMORY {
  cyclic (rx) : ORIGIN = 0x4be3c, LENGTH = 0x450
  records (rx) : ORIGIN = 0x4d818, LENGTH = 0xe4
  bank (rx) : ORIGIN = 0xb24000, LENGTH = 0x1000
}

k8_timer_insert = 0x44c60;
k8_timer_remove = 0x44ca8;

SECTIONS {
  .cyclic : {
    KEEP(*(.text.k8_entry_configure))
    . = 0x4be84; KEEP(*(.text.k8_entry_schedule))
    . = 0x4beb0; KEEP(*(.text.k8_entry_expire))
    . = 0x4bf3c; KEEP(*(.text.k8_entry_initialize))
    . = 0x4bfcc; KEEP(*(.text.k8_entry_start))
    . = 0x4c13c; KEEP(*(.text.k8_entry_stop))
    . = 0x4c28c;
  } > cyclic =0xf000f0e7
  .records : {
    KEEP(*(.text.k8_entry_create))
    . = 0x4d8a8; KEEP(*(.text.k8_entry_delete))
    . = 0x4d8fc;
  } > records =0xf000f0e7
  .bank : {
    __k8_bank_start = .;
    *(.text .text.*)
    *(.rodata .rodata.*)
    __k8_bank_end = .;
  } > bank =0xf000f0e7
  .forbidden (NOLOAD) : { *(.data .data.* .bss .bss.* COMMON) } > bank
  .ARM.attributes 0 : { *(.ARM.attributes) }
  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx .ARM.exidx.* .ARM.extab .ARM.extab.* .comment .note .note.*) }
}

ASSERT(xm1_k8_configure == 0x4be3c && xm1_k8_schedule == 0x4be84 && xm1_k8_expire == 0x4beb0, "a cyclic entry moved")
ASSERT(xm1_k8_initialize == 0x4bf3c && xm1_k8_start == 0x4bfcc && xm1_k8_stop == 0x4c13c, "a cyclic entry moved")
ASSERT(xm1_k8_create == 0x4d818 && xm1_k8_delete == 0x4d8a8, "a cyclic record entry moved")
ASSERT(SIZEOF(.forbidden) == 0, "writable data present")
