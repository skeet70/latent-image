/* KD4c, loader A: the owned vector entries in a run of K7b's fill and one of K2's. `xm1_vector_switch` points the
   vector slots at them; stock's bodies at 0x40100 stay. */
ENTRY(xm1_vector_switch)

MEMORY {
  entries (rx) : ORIGIN = 0x45830, LENGTH = 0x310
  bodies (rx) : ORIGIN = 0x48b34, LENGTH = 0x304
}

xm1_vector_dispatcher = 0x40cac;
xm1_vector_vfp_owner = 0x42420;
xm1_vector_enter = 0x430a8;
xm1_vector_leave = 0x431d8;
xm1_vector_dispatch = 0x4375c;
xm1_exception_stock_identity = 0x427b8;
xm1_exception_stock_try = 0x427d4;
xm1_exception_stock_release = 0x427fc;
xm1_exception_stock_log = 0x41668;
/* vector-wait.ld */
xm1_spin_vector_wait = 0xb285b8;
xm1_vector_permit_wait = 0x724b68;
xm1_vector_permit_signal = 0x724c00;
xm1_vector_critical_enter = 0x7235d8;
xm1_vector_critical_leave = 0x7236b0;
xm1_vector_current_task = 0x723cb8;
xm1_vector_send = 0x72503c;
xm1_vector_job_complete = 0x6b0650;
/* vectors-b.ld asserts it. */
xm1_vector_switch_secondary = 0xd8c2c;

SECTIONS {
  .entries : {
    KEEP(*(.text.vector_irq))
    KEEP(*(.text.vector_undefined))
    KEEP(*(.text.vector_svc))
    KEEP(*(.text.vector_fiq))
    KEEP(*(.text.vector_reserved))
    KEEP(*(.text.vector_after_write))
  } > entries
  .bodies : {
    KEEP(*(.text.vector_open))
    KEEP(*(.text.vector_close))
    KEEP(*(.text.vector_switch))
    KEEP(*(.text.vector_slots))
    KEEP(*(.text.vector_fiq_hook))
  } > bodies
  .forbidden (NOLOAD) : { *(.text .text.* .rodata .rodata.* .data .data.* .bss .bss.* COMMON) } > bodies
  .ARM.attributes 0 : { *(.ARM.attributes) }
  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx .ARM.exidx.* .ARM.extab .ARM.extab.* .comment .note .note.*) }
}

ASSERT(SIZEOF(.forbidden) == 0, "unplaced code or writable data")
ASSERT(xm1_vector_after_write == 0x459c8, "the journal writer's hook moved (cold-file-service.ld)")
