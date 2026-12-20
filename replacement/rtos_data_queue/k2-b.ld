/* K2 loader B: the data-queue and fixed-pool entries at their stock addresses and the bodies packed into
   the retired stock runs between them, largest first into the gap it leaves least of; each gap is filled with udf. The
   stock deletes 0xdd504 and 0xdd754 stay. A body that changes size needs the packing recomputed. */
ENTRY(xm1_rtos_data_queue_create)

MEMORY {
  fp_unchecked (rx) : ORIGIN = 0xd11cc, LENGTH = 0x4
  fp_g0 (rx) : ORIGIN = 0xd11d0, LENGTH = 0xec
  dq_g0 (rx) : ORIGIN = 0xd8e9c, LENGTH = 0x11c
  dq_send (rx) : ORIGIN = 0xd8fb8, LENGTH = 0x8
  dq_g1 (rx) : ORIGIN = 0xd8fc0, LENGTH = 0x308
  dq_send_poll (rx) : ORIGIN = 0xd92c8, LENGTH = 0x8
  dq_g2 (rx) : ORIGIN = 0xd92d0, LENGTH = 0x218
  dq_send_poll_handler (rx) : ORIGIN = 0xd94e8, LENGTH = 0x8
  dq_g3 (rx) : ORIGIN = 0xd94f0, LENGTH = 0x1e8
  dq_send_timeout (rx) : ORIGIN = 0xd96d8, LENGTH = 0x8
  dq_g4 (rx) : ORIGIN = 0xd96e0, LENGTH = 0x3cc
  dq_force_send (rx) : ORIGIN = 0xd9aac, LENGTH = 0x8
  dq_g5 (rx) : ORIGIN = 0xd9ab4, LENGTH = 0x238
  dq_force_send_handler (rx) : ORIGIN = 0xd9cec, LENGTH = 0x8
  dq_g6 (rx) : ORIGIN = 0xd9cf4, LENGTH = 0x1f8
  dq_receive (rx) : ORIGIN = 0xd9eec, LENGTH = 0x8
  dq_g7 (rx) : ORIGIN = 0xd9ef4, LENGTH = 0x3bc
  dq_receive_poll (rx) : ORIGIN = 0xda2b0, LENGTH = 0x8
  dq_g8 (rx) : ORIGIN = 0xda2b8, LENGTH = 0x274
  dq_receive_timeout (rx) : ORIGIN = 0xda52c, LENGTH = 0x8
  dq_g9 (rx) : ORIGIN = 0xda534, LENGTH = 0x448
  fp_g1 (rx) : ORIGIN = 0xdb3dc, LENGTH = 0x64
  fp_get (rx) : ORIGIN = 0xdb440, LENGTH = 0x8
  fp_g2 (rx) : ORIGIN = 0xdb448, LENGTH = 0x248
  fp_poll (rx) : ORIGIN = 0xdb690, LENGTH = 0x8
  fp_g3 (rx) : ORIGIN = 0xdb698, LENGTH = 0x13c
  fp_timed (rx) : ORIGIN = 0xdb7d4, LENGTH = 0x8
  fp_g4 (rx) : ORIGIN = 0xdb7dc, LENGTH = 0x29c
  fp_release (rx) : ORIGIN = 0xdba78, LENGTH = 0x8
  fp_g5 (rx) : ORIGIN = 0xdba80, LENGTH = 0x28c
  dq_create (rx) : ORIGIN = 0xdd460, LENGTH = 0x4
  dq_g10 (rx) : ORIGIN = 0xdd464, LENGTH = 0xa0
  fp_create (rx) : ORIGIN = 0xdd688, LENGTH = 0x8
  fp_g6 (rx) : ORIGIN = 0xdd690, LENGTH = 0xc4
}

INCLUDE k2-b-seams.ld

SECTIONS {
  .fp_unchecked : { KEEP(*(.text.fp_entry_unchecked)) } > fp_unchecked
  .fp_g0 : {
    *(.text.fp_body_create_pool)
    . = ORIGIN(fp_g0) + LENGTH(fp_g0);
  } > fp_g0 =0xf000f0e7
  .dq_g0 : {
    *(.text.queue_progress_count)
    *(.rodata.str4.4)
    . = ORIGIN(dq_g0) + LENGTH(dq_g0);
  } > dq_g0 =0xf000f0e7
  .dq_send : { KEEP(*(.text.dq_send)) } > dq_send
  .dq_g1 : {
    *(.text.dq_body_create)
    *(.text._RINvNtNtCs6Ejl1fLoMTX_17xm1_k2_data_queue10data_queue3ops5blockNtB6_3CpuEB6_)
    *(.text._RINvNtNtCs6Ejl1fLoMTX_17xm1_k2_data_queue10data_queue3ops11take_senderNtB6_3CpuEB6_)
    *(.text.xm1_rtos_data_queue_service)
    *(.rodata..Lswitch.table._RNvCs6Ejl1fLoMTX_17xm1_k2_data_queue7service)
    . = ORIGIN(dq_g1) + LENGTH(dq_g1);
  } > dq_g1 =0xf000f0e7
  .dq_send_poll : { KEEP(*(.text.dq_send_poll)) } > dq_send_poll
  .dq_g2 : {
    *(.text.fp_body_get)
    . = ORIGIN(dq_g2) + LENGTH(dq_g2);
  } > dq_g2 =0xf000f0e7
  .dq_send_poll_handler : { KEEP(*(.text.dq_send_poll_handler)) } > dq_send_poll_handler
  .dq_g3 : {
    *(.text._RINvNtNtCs6Ejl1fLoMTX_17xm1_k2_data_queue10data_queue3ops13send_blockingNtB6_3CpuEB6_)
    . = ORIGIN(dq_g3) + LENGTH(dq_g3);
  } > dq_g3 =0xf000f0e7
  .dq_send_timeout : { KEEP(*(.text.dq_send_timeout)) } > dq_send_timeout
  .dq_g4 : {
    *(.text.fp_body_unchecked_entry)
    *(.text._RNvCs6Ejl1fLoMTX_17xm1_k2_data_queue15attempt_receive)
    *(.text._RNvCs6Ejl1fLoMTX_17xm1_k2_data_queue23attempt_receive_timeout)
    *(.text.fp_body_resume)
    *(.text._RINvNtNtCs6Ejl1fLoMTX_17xm1_k2_data_queue10data_queue3ops14resume_receiveNtB6_3CpuEB6_)
    *(.text._RNvXs_Cs6Ejl1fLoMTX_17xm1_k2_data_queueNtB4_3CpuNtNtNtB4_10data_queue3env3Env13waiter_domain)
    . = ORIGIN(dq_g4) + LENGTH(dq_g4);
  } > dq_g4 =0xf000f0e7
  .dq_force_send : { KEEP(*(.text.dq_force_send)) } > dq_force_send
  .dq_g5 : {
    *(.text._RNvCs6Ejl1fLoMTX_17xm1_k2_data_queue17attempt_send_poll)
    *(.text.fp_body_poll_unchecked)
    *(.rodata..Lswitch.table.xm1_rtos_fixed_pool_service.29)
    . = ORIGIN(dq_g5) + LENGTH(dq_g5);
  } > dq_g5 =0xf000f0e7
  .dq_force_send_handler : { KEEP(*(.text.dq_force_send_handler)) } > dq_force_send_handler
  .dq_g6 : {
    *(.text.fp_body_release)
    . = ORIGIN(dq_g6) + LENGTH(dq_g6);
  } > dq_g6 =0xf000f0e7
  .dq_receive : { KEEP(*(.text.dq_receive)) } > dq_receive
  .dq_g7 : {
    *(.text._RNvCs6Ejl1fLoMTX_17xm1_k2_data_queue7service)
    *(.text._RNvXCslITSRXgYQI1_17xm1_k2_fixed_poolNtB2_3CpuNtNtNtB2_10fixed_pool7machine7Machine4note)
    . = ORIGIN(dq_g7) + LENGTH(dq_g7);
  } > dq_g7 =0xf000f0e7
  .dq_receive_poll : { KEEP(*(.text.dq_receive_poll)) } > dq_receive_poll
  .dq_g8 : {
    *(.text.xm1_rtos_fixed_pool_service)
    *(.rodata..Lswitch.table.xm1_rtos_fixed_pool_service.33)
    . = ORIGIN(dq_g8) + LENGTH(dq_g8);
  } > dq_g8 =0xf000f0e7
  .dq_receive_timeout : { KEEP(*(.text.dq_receive_timeout)) } > dq_receive_timeout
  .dq_g9 : {
    *(.text.fp_body_take)
    *(.text._RINvNtNtCs6Ejl1fLoMTX_17xm1_k2_data_queue10data_queue3ops9task_waitNtB6_3CpuEB6_)
    *(.text._RNvCs6Ejl1fLoMTX_17xm1_k2_data_queue20attempt_receive_poll)
    *(.text.fp_body_poll)
    *(.text.queue_progress_raise)
    *(.text._RINvNtNtCs6Ejl1fLoMTX_17xm1_k2_data_queue10data_queue3ops9timer_forNtB6_3CpuEB6_)
    *(.text._RINvMNtNtCs6Ejl1fLoMTX_17xm1_k2_data_queue10data_queue4ringNtB3_4Ring3popNtB7_3CpuEB7_)
    *(.rodata.cst16)
    *(.rodata.cst32)
    *(.rodata..Lswitch.table.xm1_rtos_fixed_pool_poll_unchecked_body)
    *(.rodata..Lswitch.table.xm1_rtos_fixed_pool_poll_unchecked_body.27)
    *(.rodata..Lswitch.table.xm1_rtos_fixed_pool_service)
    *(.rodata..Lswitch.table.xm1_rtos_fixed_pool_service.30)
    *(.rodata..Lswitch.table.xm1_rtos_fixed_pool_service.31)
    *(.rodata..Lswitch.table.xm1_rtos_fixed_pool_service.32)
    *(.text._RINvNtNtCs6Ejl1fLoMTX_17xm1_k2_data_queue10data_queue3env6unlinkNtB6_3CpuEB6_)
    *(.text._RNvXs_Cs6Ejl1fLoMTX_17xm1_k2_data_queueNtB4_3CpuNtNtNtB4_10data_queue3env3Env10note_depth)
    . = ORIGIN(dq_g9) + LENGTH(dq_g9);
  } > dq_g9 =0xf000f0e7
  .fp_g1 : {
    *(.text._RNvXs_Cs6Ejl1fLoMTX_17xm1_k2_data_queueNtB4_3CpuNtNtNtB4_10data_queue3env3Env10queue_wait)
    . = ORIGIN(fp_g1) + LENGTH(fp_g1);
  } > fp_g1 =0xf000f0e7
  .fp_get : { KEEP(*(.text.fp_entry_get)) } > fp_get
  .fp_g2 : {
    *(.text._RNvCs6Ejl1fLoMTX_17xm1_k2_data_queue18attempt_force_send)
    *(.text._RNvCs6Ejl1fLoMTX_17xm1_k2_data_queue12attempt_send)
    . = ORIGIN(fp_g2) + LENGTH(fp_g2);
  } > fp_g2 =0xf000f0e7
  .fp_poll : { KEEP(*(.text.fp_entry_poll)) } > fp_poll
  .fp_g3 : {
    *(.text._RNCNvCs6Ejl1fLoMTX_17xm1_k2_data_queue7service0B3_)
    . = ORIGIN(fp_g3) + LENGTH(fp_g3);
  } > fp_g3 =0xf000f0e7
  .fp_timed : { KEEP(*(.text.fp_entry_timed)) } > fp_timed
  .fp_g4 : {
    *(.text.fp_body_admit)
    *(.text._RINvMNtNtCs6Ejl1fLoMTX_17xm1_k2_data_queue10data_queue4ringNtB3_4Ring6appendNtB7_3CpuEB7_)
    . = ORIGIN(fp_g4) + LENGTH(fp_g4);
  } > fp_g4 =0xf000f0e7
  .fp_release : { KEEP(*(.text.fp_entry_release)) } > fp_release
  .fp_g5 : {
    *(.text._RINvNtNtCs6Ejl1fLoMTX_17xm1_k2_data_queue10data_queue3ops7receiveNtB6_3CpuEB6_)
    *(.text._RINvNtNtCs6Ejl1fLoMTX_17xm1_k2_data_queue10data_queue3env14dispatch_afterNtB6_3CpuEB6_)
    . = ORIGIN(fp_g5) + LENGTH(fp_g5);
  } > fp_g5 =0xf000f0e7
  .dq_create : { KEEP(*(.text.dq_create)) } > dq_create
  .dq_g10 : {
    *(.text._RINvNtNtCs6Ejl1fLoMTX_17xm1_k2_data_queue10data_queue3ops16handoff_receiverNtB6_3CpuEB6_)
    *(.rodata..Lswitch.table.xm1_rtos_fixed_pool_service.34)
    . = ORIGIN(dq_g10) + LENGTH(dq_g10);
  } > dq_g10 =0xf000f0e7
  .fp_create : { KEEP(*(.text.fp_entry_create)) } > fp_create
  .fp_g6 : {
    *(.text._RINvNtNtCs6Ejl1fLoMTX_17xm1_k2_data_queue10data_queue3env7releaseNtB6_3CpuEB6_)
    . = ORIGIN(fp_g6) + LENGTH(fp_g6);
  } > fp_g6 =0xf000f0e7
  .ARM.attributes 0 : { *(.ARM.attributes) }
  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx .ARM.exidx.* .ARM.extab .ARM.extab.* .comment .note .note.*) }
}

ASSERT(xm1_rtos_data_queue_send == 0xd8fb8, "dq_send entry moved")
ASSERT(xm1_rtos_data_queue_send_poll == 0xd92c8, "dq_send_poll entry moved")
ASSERT(xm1_rtos_data_queue_send_poll_handler == 0xd94e8, "dq_send_poll_handler entry moved")
ASSERT(xm1_rtos_data_queue_send_timeout == 0xd96d8, "dq_send_timeout entry moved")
ASSERT(xm1_rtos_data_queue_force_send == 0xd9aac, "dq_force_send entry moved")
ASSERT(xm1_rtos_data_queue_force_send_handler == 0xd9cec, "dq_force_send_handler entry moved")
ASSERT(xm1_rtos_data_queue_receive == 0xd9eec, "dq_receive entry moved")
ASSERT(xm1_rtos_data_queue_receive_poll == 0xda2b0, "dq_receive_poll entry moved")
ASSERT(xm1_rtos_data_queue_receive_timeout == 0xda52c, "dq_receive_timeout entry moved")
ASSERT(xm1_rtos_fixed_pool_poll_unchecked == 0xd11cc, "fp_unchecked entry moved")
ASSERT(xm1_rtos_fixed_pool_get == 0xdb440, "fp_get entry moved")
ASSERT(xm1_rtos_fixed_pool_poll == 0xdb690, "fp_poll entry moved")
ASSERT(xm1_rtos_fixed_pool_timed_get == 0xdb7d4, "fp_timed entry moved")
ASSERT(xm1_rtos_fixed_pool_release == 0xdba78, "fp_release entry moved")
ASSERT(xm1_rtos_data_queue_create == 0xdd460, "dq_create entry moved")
ASSERT(xm1_rtos_fixed_pool_create == 0xdd688, "fp_create entry moved")
