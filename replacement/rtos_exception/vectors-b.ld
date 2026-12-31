/* KD4c, loader B: the owned vector entries in a run of K7b's fill and one of K2's. `xm1_vector_switch` points the
   vector slots at them; stock's bodies at 0xd0100 stay. */
ENTRY(xm1_vector_switch)

MEMORY {
  entries (rx) : ORIGIN = 0xd57f0, LENGTH = 0x310
  bodies (rx) : ORIGIN = 0xd8af4, LENGTH = 0x304
}

xm1_vector_dispatcher = 0xd0cac;
xm1_vector_vfp_owner = 0xd2420;
xm1_vector_enter = 0xd30a8;
xm1_vector_leave = 0xd31d8;
xm1_vector_dispatch = 0xd375c;
xm1_exception_stock_identity = 0xd27b8;
xm1_exception_stock_try = 0xd27d4;
xm1_exception_stock_release = 0xd27fc;
xm1_exception_stock_log = 0xd1668;
/* vector-wait.ld */
xm1_spin_vector_wait = 0xb285b8;

SECTIONS {
  .entries : {
    KEEP(*(.text.vector_irq))
    KEEP(*(.text.vector_undefined))
    KEEP(*(.text.vector_svc))
    KEEP(*(.text.vector_fiq))
    KEEP(*(.text.vector_reserved))
    KEEP(*(.text.vector_fiq_hook))
  } > entries
  .bodies : {
    KEEP(*(.text.vector_open))
    KEEP(*(.text.vector_close))
    KEEP(*(.text.vector_switch))
    KEEP(*(.text.vector_slots))
  } > bodies
  .forbidden (NOLOAD) : { *(.text .text.* .rodata .rodata.* .data .data.* .bss .bss.* COMMON) } > bodies
  .ARM.attributes 0 : { *(.ARM.attributes) }
  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx .ARM.exidx.* .ARM.extab .ARM.extab.* .comment .note .note.*) }
}

ASSERT(!DEFINED(xm1_vector_switch) || xm1_vector_switch == 0xd8c2c, "vectors-a.ld names another address for the switch")
ASSERT(SIZEOF(.forbidden) == 0, "unplaced code or writable data")
