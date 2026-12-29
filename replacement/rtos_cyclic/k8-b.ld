/* K8 loader B: each cyclic entry but the stock configure a branch at its stock address over the stock runs, filled with
   udf: schedule through stop, then create and delete.
   `harness` holds the bodies where the native harness maps them. It is not a placement: a stage reads `.bank` and
   `*_bank_start`, which this link does not define. */
ENTRY(xm1_k8_expire)

MEMORY {
  cyclic (rx) : ORIGIN = 0xdbe44, LENGTH = 0x408
  records (rx) : ORIGIN = 0xdd7dc, LENGTH = 0xe4
  harness (rx) : ORIGIN = 0xbec000, LENGTH = 0x1000
}

k8_timer_insert = 0xd4c20;
k8_timer_remove = 0xd4c68;

SECTIONS {
  .cyclic : {
    KEEP(*(.text.k8_entry_schedule))
    . = 0xdbe70; KEEP(*(.text.k8_entry_expire))
    . = 0xdbefc; KEEP(*(.text.k8_entry_initialize))
    . = 0xdbf8c; KEEP(*(.text.k8_entry_start))
    . = 0xdc0fc; KEEP(*(.text.k8_entry_stop))
    . = 0xdc24c;
  } > cyclic =0xf000f0e7
  .records : {
    KEEP(*(.text.k8_entry_create))
    . = 0xdd86c; KEEP(*(.text.k8_entry_delete))
    . = 0xdd8c0;
  } > records =0xf000f0e7
  .harness : {
    __k8_harness_start = .;
    *(.text .text.*)
    *(.rodata .rodata.*)
    __k8_harness_end = .;
  } > harness =0xf000f0e7
  .forbidden (NOLOAD) : { *(.data .data.* .bss .bss.* COMMON) } > harness
  .ARM.attributes 0 : { *(.ARM.attributes) }
  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx .ARM.exidx.* .ARM.extab .ARM.extab.* .comment .note .note.*) }
}

ASSERT(xm1_k8_schedule == 0xdbe44 && xm1_k8_expire == 0xdbe70, "a cyclic entry moved")
ASSERT(xm1_k8_initialize == 0xdbefc && xm1_k8_start == 0xdbf8c && xm1_k8_stop == 0xdc0fc, "a cyclic entry moved")
ASSERT(xm1_k8_create == 0xdd7dc && xm1_k8_delete == 0xdd86c, "a cyclic record entry moved")
ASSERT(SIZEOF(.forbidden) == 0, "writable data present")
