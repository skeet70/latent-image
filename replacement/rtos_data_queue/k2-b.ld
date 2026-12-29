/* K2 loader B: the data-queue and fixed-pool entries as veneers over the retired stock runs, filled with udf.
   `harness` holds the bodies where the native harness maps them. It is not a placement: a stage reads `.bank` and
   `*_bank_start`, which this link does not define. */
ENTRY(xm1_rtos_data_queue_create)

MEMORY {
  dq_ring (rx) : ORIGIN = 0xd8e9c, LENGTH = 0x1ae0
  dq_objects (rx) : ORIGIN = 0xdd460, LENGTH = 0x120
  fp_unchecked (rx) : ORIGIN = 0xd11cc, LENGTH = 0xf0
  fp_blocks (rx) : ORIGIN = 0xdb3dc, LENGTH = 0x930
  fp_objects (rx) : ORIGIN = 0xdd688, LENGTH = 0x154
  harness (rx) : ORIGIN = 0xbc0000, LENGTH = 0x7400
}

INCLUDE k2-b-seams.ld

SECTIONS {
  .dq_ring : {
    . = 0xd8fb8; KEEP(*(.text.dq_send))
    . = 0xd92c8; KEEP(*(.text.dq_send_poll))
    . = 0xd94e8; KEEP(*(.text.dq_send_poll_handler))
    . = 0xd96d8; KEEP(*(.text.dq_send_timeout))
    . = 0xd9aac; KEEP(*(.text.dq_force_send))
    . = 0xd9cec; KEEP(*(.text.dq_force_send_handler))
    . = 0xd9eec; KEEP(*(.text.dq_receive))
    . = 0xda2b0; KEEP(*(.text.dq_receive_poll))
    . = 0xda52c; KEEP(*(.text.dq_receive_timeout))
    . = 0xda97c;
  } > dq_ring =0xf000f0e7
  .dq_objects : {
    KEEP(*(.text.dq_create))
    . = 0xdd504; KEEP(*(.text.dq_delete))
    . = 0xdd580;
  } > dq_objects =0xf000f0e7
  .fp_unchecked : { KEEP(*(.text.fp_entry_unchecked)) . = 0xd12bc; } > fp_unchecked =0xf000f0e7
  .fp_blocks : {
    . = 0xdb440; KEEP(*(.text.fp_entry_get))
    . = 0xdb690; KEEP(*(.text.fp_entry_poll))
    . = 0xdb7d4; KEEP(*(.text.fp_entry_timed))
    . = 0xdba78; KEEP(*(.text.fp_entry_release))
    . = 0xdbd0c;
  } > fp_blocks =0xf000f0e7
  .fp_objects : {
    KEEP(*(.text.fp_entry_create))
    . = 0xdd754; KEEP(*(.text.fp_entry_delete))
    . = 0xdd7dc;
  } > fp_objects =0xf000f0e7
  .harness : {
    __k2_harness_start = .;
    *(.text .text.*)
    *(.rodata .rodata.*)
    __k2_harness_end = .;
  } > harness =0xf000f0e7
  .forbidden (NOLOAD) : { *(.data .data.* .bss .bss.* COMMON) } > harness
  .ARM.attributes 0 : { *(.ARM.attributes) }
  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx .ARM.exidx.* .ARM.extab .ARM.extab.* .comment .note .note.*) }
}

ASSERT(xm1_rtos_data_queue_create == 0xdd460, "create entry moved")
ASSERT(xm1_rtos_data_queue_delete == 0xdd504, "delete entry moved")
ASSERT(xm1_rtos_data_queue_send == 0xd8fb8, "send entry moved")
ASSERT(xm1_rtos_data_queue_send_poll == 0xd92c8, "send_poll entry moved")
ASSERT(xm1_rtos_data_queue_send_poll_handler == 0xd94e8, "send_poll_handler entry moved")
ASSERT(xm1_rtos_data_queue_send_timeout == 0xd96d8, "send_timeout entry moved")
ASSERT(xm1_rtos_data_queue_force_send == 0xd9aac, "force_send entry moved")
ASSERT(xm1_rtos_data_queue_force_send_handler == 0xd9cec, "force_send_handler entry moved")
ASSERT(xm1_rtos_data_queue_receive == 0xd9eec, "receive entry moved")
ASSERT(xm1_rtos_data_queue_receive_poll == 0xda2b0, "receive_poll entry moved")
ASSERT(xm1_rtos_data_queue_receive_timeout == 0xda52c, "receive_timeout entry moved")
ASSERT(xm1_rtos_fixed_pool_poll_unchecked == 0xd11cc, "unchecked entry moved")
ASSERT(xm1_rtos_fixed_pool_get == 0xdb440, "get entry moved")
ASSERT(xm1_rtos_fixed_pool_poll == 0xdb690, "poll entry moved")
ASSERT(xm1_rtos_fixed_pool_timed_get == 0xdb7d4, "timed get entry moved")
ASSERT(xm1_rtos_fixed_pool_release == 0xdba78, "release entry moved")
ASSERT(xm1_rtos_fixed_pool_create == 0xdd688, "pool create entry moved")
ASSERT(xm1_rtos_fixed_pool_delete == 0xdd754, "pool delete entry moved")
ASSERT(SIZEOF(.forbidden) == 0, "writable data present")
