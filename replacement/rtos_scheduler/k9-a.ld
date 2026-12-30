/* K9 loader A: acquire, release, find and notify in place at their stock entries; a veneer at insert, remove, reset,
   prepare, requeue and rotate, udf over the rest of their stock extents, and their bodies in the bank above the witness
   code. One output section per contiguous run. */
ENTRY(xm1_rtos_scheduler_acquire)

MEMORY {
  lock (rx) : ORIGIN = 0x439d8, LENGTH = 0x64
  lists (rx) : ORIGIN = 0x43c48, LENGTH = 0x1d0
  prepare (rx) : ORIGIN = 0x43f70, LENGTH = 0x2c
  tail (rx) : ORIGIN = 0x44018, LENGTH = 0x19c
  bank (rx) : ORIGIN = 0xb26000, LENGTH = 0x1000
}

xm1_rtos_scheduler_stock_raise_irq = 0x433e4;
/* The bounded wait's acquire entry, in the witness's second bank (witness-spin.ld). */
xm1_spin_acquire = 0xb28018;

SECTIONS {
  .lock : {
    KEEP(*(.text.acquire))
    __acquire_body_end = .;
    . = 0x43a14; KEEP(*(.text.release))
    __release_body_end = .;
    . = 0x43a3c;
  } > lock =0xf000f0e7
  .lists : {
    KEEP(*(.text.find))
    __find_body_end = .;
    . = 0x43ca4; KEEP(*(.text.k9_veneer_insert))
    . = 0x43d20; KEEP(*(.text.k9_veneer_remove))
    . = 0x43dd0; KEEP(*(.text.k9_veneer_reset))
    . = 0x43e18;
  } > lists =0xf000f0e7
  .prepare : {
    KEEP(*(.text.prepare))
    . = 0x43f9c;
  } > prepare =0xf000f0e7
  .tail : {
    KEEP(*(.text.notify))
    __notify_body_end = .;
    . = 0x44044; KEEP(*(.text.k9_veneer_requeue))
    . = 0x44134; KEEP(*(.text.k9_veneer_rotate))
    . = 0x441b4;
  } > tail =0xf000f0e7
  .bank : {
    __k9_bank_start = .;
    KEEP(*(.text.insert))
    KEEP(*(.text.remove))
    KEEP(*(.text.reset))
    KEEP(*(.text.prepare_body))
    KEEP(*(.text.requeue))
    KEEP(*(.text.rotate))
    *(.text .text.*)
    *(.rodata .rodata.*)
    __k9_bank_end = .;
  } > bank =0xf000f0e7
  .forbidden (NOLOAD) : { *(.data .data.* .bss .bss.* COMMON) } > bank
  .ARM.attributes 0 : { *(.ARM.attributes) }
  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx .ARM.exidx.* .ARM.extab .ARM.extab.* .comment .note .note.*) }
}

ASSERT(xm1_rtos_scheduler_acquire == 0x439d8, "acquire entry moved")
ASSERT(xm1_k9_acquire_head == 0x439dc, "the loop head the bounded wait returns to moved")
ASSERT(__acquire_body_end <= 0x43a14, "acquire body exceeds its stock extent")
ASSERT(xm1_rtos_scheduler_release == 0x43a14, "release entry moved")
ASSERT(__release_body_end <= 0x43a3c, "release body exceeds its stock extent")
ASSERT(xm1_rtos_scheduler_find == 0x43c48, "find entry moved")
ASSERT(__find_body_end <= 0x43ca4, "find body exceeds its stock extent")
ASSERT(xm1_k9_veneer_insert == 0x43ca4, "insert veneer moved")
ASSERT(xm1_k9_veneer_remove == 0x43d20, "remove veneer moved")
ASSERT(xm1_k9_veneer_reset == 0x43dd0, "reset veneer moved")
ASSERT(xm1_rtos_scheduler_prepare == 0x43f70, "prepare veneer moved")
ASSERT(xm1_rtos_scheduler_notify == 0x44018, "notify entry moved")
ASSERT(__notify_body_end <= 0x44044, "notify body exceeds its stock extent")
ASSERT(xm1_k9_veneer_requeue == 0x44044, "requeue veneer moved")
ASSERT(xm1_k9_veneer_rotate == 0x44134, "rotate veneer moved")
ASSERT(__k9_bank_end <= 0xb27000, "the K9 bank body leaves its run")
ASSERT(SIZEOF(.forbidden) == 0, "writable data present")
