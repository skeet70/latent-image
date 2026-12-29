/* K9 loader B, for the native oracles: acquire, release, find and notify in place at their stock entries; a veneer at
   insert, remove, prepare, requeue and rotate, udf over the rest of their stock extents, and their bodies at a harness
   address (`xm1_trace_wire::domain_b_harness`). Reset stays stock. */
ENTRY(xm1_rtos_scheduler_acquire)

MEMORY {
  lock (rx) : ORIGIN = 0xd398c, LENGTH = 0x64
  lists (rx) : ORIGIN = 0xd3c04, LENGTH = 0x188
  prepare (rx) : ORIGIN = 0xd3f2c, LENGTH = 0x2c
  tail (rx) : ORIGIN = 0xd3fd4, LENGTH = 0x1a0
  harness (rx) : ORIGIN = 0xbf0000, LENGTH = 0x1000
}

xm1_rtos_scheduler_stock_raise_irq = 0xd33e4;
/* Unbounded, as stock's 0xd39b0. */
xm1_spin_acquire = xm1_k9_acquire_head;

SECTIONS {
  .lock : {
    KEEP(*(.text.acquire))
    __acquire_body_end = .;
    . = 0xd39c8; KEEP(*(.text.release))
    __release_body_end = .;
    . = 0xd39f0;
  } > lock =0xf000f0e7
  .lists : {
    KEEP(*(.text.find))
    __find_body_end = .;
    . = 0xd3c60; KEEP(*(.text.k9_veneer_insert))
    . = 0xd3cdc; KEEP(*(.text.k9_veneer_remove))
    . = 0xd3d8c;
  } > lists =0xf000f0e7
  .prepare : {
    KEEP(*(.text.prepare))
    . = 0xd3f58;
  } > prepare =0xf000f0e7
  .tail : {
    KEEP(*(.text.notify))
    __notify_body_end = .;
    . = 0xd4004; KEEP(*(.text.k9_veneer_requeue))
    . = 0xd40f4; KEEP(*(.text.k9_veneer_rotate))
    . = 0xd4174;
  } > tail =0xf000f0e7
  .harness : {
    __k9_harness_start = .;
    KEEP(*(.text.insert))
    KEEP(*(.text.remove))
    KEEP(*(.text.prepare_body))
    KEEP(*(.text.requeue))
    KEEP(*(.text.rotate))
    *(.text .text.*)
    *(.rodata .rodata.*)
    __k9_harness_end = .;
  } > harness =0xf000f0e7
  .forbidden (NOLOAD) : { *(.data .data.* .bss .bss.* COMMON) } > harness
  .ARM.attributes 0 : { *(.ARM.attributes) }
  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx .ARM.exidx.* .ARM.extab .ARM.extab.* .comment .note .note.*) }
}

ASSERT(xm1_rtos_scheduler_acquire == 0xd398c, "acquire entry moved")
ASSERT(__acquire_body_end <= 0xd39c8, "acquire body exceeds its stock extent")
ASSERT(xm1_rtos_scheduler_release == 0xd39c8, "release entry moved")
ASSERT(__release_body_end <= 0xd39f0, "release body exceeds its stock extent")
ASSERT(xm1_rtos_scheduler_find == 0xd3c04, "find entry moved")
ASSERT(__find_body_end <= 0xd3c60, "find body exceeds its stock extent")
ASSERT(xm1_k9_veneer_insert == 0xd3c60, "insert veneer moved")
ASSERT(xm1_k9_veneer_remove == 0xd3cdc, "remove veneer moved")
ASSERT(xm1_rtos_scheduler_prepare == 0xd3f2c, "prepare veneer moved")
ASSERT(xm1_rtos_scheduler_notify == 0xd3fd4, "notify entry moved")
ASSERT(__notify_body_end <= 0xd4004, "notify body exceeds its stock extent")
ASSERT(xm1_k9_veneer_requeue == 0xd4004, "requeue veneer moved")
ASSERT(xm1_k9_veneer_rotate == 0xd40f4, "rotate veneer moved")
ASSERT(SIZEOF(.forbidden) == 0, "writable data present")
