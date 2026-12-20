/* K2 loader A: the data-queue and fixed-pool entries as veneers over the retired stock runs, filled with
   udf, and the bodies in the fixed bank. One output section per run. */
ENTRY(xm1_rtos_data_queue_create)

MEMORY {
  dq_ring (rx) : ORIGIN = 0x48edc, LENGTH = 0x1ae0
  dq_objects (rx) : ORIGIN = 0x4d49c, LENGTH = 0x120
  fp_unchecked (rx) : ORIGIN = 0x411cc, LENGTH = 0xf0
  fp_blocks (rx) : ORIGIN = 0x4b41c, LENGTH = 0x930
  fp_objects (rx) : ORIGIN = 0x4d6c4, LENGTH = 0x154
  bank (rx) : ORIGIN = 0xb10c00, LENGTH = 0x3400
}

INCLUDE k2-a-seams.ld

SECTIONS {
  .dq_ring : {
    . = 0x48ff8; KEEP(*(.text.dq_send))
    . = 0x49308; KEEP(*(.text.dq_send_poll))
    . = 0x49528; KEEP(*(.text.dq_send_poll_handler))
    . = 0x49718; KEEP(*(.text.dq_send_timeout))
    . = 0x49aec; KEEP(*(.text.dq_force_send))
    . = 0x49d2c; KEEP(*(.text.dq_force_send_handler))
    . = 0x49f2c; KEEP(*(.text.dq_receive))
    . = 0x4a2f0; KEEP(*(.text.dq_receive_poll))
    . = 0x4a56c; KEEP(*(.text.dq_receive_timeout))
    . = 0x4a9bc;
  } > dq_ring =0xf000f0e7
  .dq_objects : {
    KEEP(*(.text.dq_create))
    . = 0x4d540; KEEP(*(.text.dq_delete))
    . = 0x4d5bc;
  } > dq_objects =0xf000f0e7
  .fp_unchecked : { KEEP(*(.text.fp_entry_unchecked)) . = 0x412bc; } > fp_unchecked =0xf000f0e7
  .fp_blocks : {
    . = 0x4b480; KEEP(*(.text.fp_entry_get))
    . = 0x4b6d0; KEEP(*(.text.fp_entry_poll))
    . = 0x4b814; KEEP(*(.text.fp_entry_timed))
    . = 0x4bab8; KEEP(*(.text.fp_entry_release))
    . = 0x4bd4c;
  } > fp_blocks =0xf000f0e7
  .fp_objects : {
    KEEP(*(.text.fp_entry_create))
    . = 0x4d790; KEEP(*(.text.fp_entry_delete))
    . = 0x4d818;
  } > fp_objects =0xf000f0e7
  .bank : {
    __k2_bank_start = .;
    *(.text .text.*)
    *(.rodata .rodata.*)
    __k2_bank_end = .;
  } > bank =0xf000f0e7
  .forbidden (NOLOAD) : { *(.data .data.* .bss .bss.* COMMON) } > bank
  .ARM.attributes 0 : { *(.ARM.attributes) }
  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx .ARM.exidx.* .ARM.extab .ARM.extab.* .comment .note .note.*) }
}

ASSERT(xm1_rtos_data_queue_create == 0x4d49c, "create entry moved")
ASSERT(xm1_rtos_data_queue_delete == 0x4d540, "delete entry moved")
ASSERT(xm1_rtos_data_queue_send == 0x48ff8, "send entry moved")
ASSERT(xm1_rtos_data_queue_send_poll == 0x49308, "send_poll entry moved")
ASSERT(xm1_rtos_data_queue_send_poll_handler == 0x49528, "send_poll_handler entry moved")
ASSERT(xm1_rtos_data_queue_send_timeout == 0x49718, "send_timeout entry moved")
ASSERT(xm1_rtos_data_queue_force_send == 0x49aec, "force_send entry moved")
ASSERT(xm1_rtos_data_queue_force_send_handler == 0x49d2c, "force_send_handler entry moved")
ASSERT(xm1_rtos_data_queue_receive == 0x49f2c, "receive entry moved")
ASSERT(xm1_rtos_data_queue_receive_poll == 0x4a2f0, "receive_poll entry moved")
ASSERT(xm1_rtos_data_queue_receive_timeout == 0x4a56c, "receive_timeout entry moved")
ASSERT(xm1_rtos_fixed_pool_poll_unchecked == 0x411cc, "unchecked entry moved")
ASSERT(xm1_rtos_fixed_pool_get == 0x4b480, "get entry moved")
ASSERT(xm1_rtos_fixed_pool_poll == 0x4b6d0, "poll entry moved")
ASSERT(xm1_rtos_fixed_pool_timed_get == 0x4b814, "timed get entry moved")
ASSERT(xm1_rtos_fixed_pool_release == 0x4bab8, "release entry moved")
ASSERT(xm1_rtos_fixed_pool_create == 0x4d6c4, "pool create entry moved")
ASSERT(xm1_rtos_fixed_pool_delete == 0x4d790, "pool delete entry moved")
ASSERT(SIZEOF(.forbidden) == 0, "writable data present")
