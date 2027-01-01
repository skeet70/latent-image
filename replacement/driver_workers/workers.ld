/* The driver workers in the stock extents they replace. */
ENTRY(xm1_job_submit)

xm1_stock_mask = 0x7235d8;
xm1_stock_restore = 0x7236b0;
xm1_stock_current_task = 0x723cb8;
xm1_stock_sleep = 0x7240c8;
xm1_stock_wake = 0x724144;
xm1_stock_set_priority = 0x723a14;
xm1_stock_take_semaphore = 0x724b68;
xm1_stock_give_semaphore = 0x724c00;
xm1_stock_create_semaphore = 0x7247ac;
xm1_stock_create_queue = 0x724cdc;
xm1_stock_create_task = 0x725dd8;
xm1_stock_send = 0x72503c;
xm1_stock_receive = 0x725318;
xm1_stock_wait_flags = 0x724480;
xm1_stock_check_stack = 0x725b74;
xm1_stock_copy = 0x722054;
xm1_stock_log = 0x726c74;
xm1_stock_trace = 0x72872c;
xm1_stock_print = 0x726658;
xm1_stock_take_number = 0x65722c;
xm1_stock_release_number = 0x65744c;
xm1_stock_start_ticks = 0x69c430;
xm1_stock_stop_ticks = 0x69c4a4;
xm1_stock_register_cyclic = 0x725424;
xm1_stock_unregister_cyclic = 0x7256c4;
xm1_stock_start_timer = 0x69b328;
xm1_stock_stop_timer = 0x69b7a4;
xm1_stock_clean_cache = 0x42634;
xm1_stock_mask_interrupts = 0x42574;
xm1_stock_restore_interrupts = 0x4257c;
xm1_stock_data_cache_off = 0x425e0;
xm1_stock_code_cache_off = 0x425d8;
xm1_stock_data_cache_on = 0x425c8;
xm1_stock_code_cache_on = 0x425d0;
xm1_witness_stack_overrun = 0x4b41c;

MEMORY
{
  INTERVAL (rx) : ORIGIN = 0x64dc9c, LENGTH = 0x64e4ac - 0x64dc9c
  START (rx) : ORIGIN = 0x69ca24, LENGTH = 0x69ca44 - 0x69ca24
  DRIVERS (rx) : ORIGIN = 0x69ca44, LENGTH = 0x69cbf0 - 0x69ca44
  CHECK (rx) : ORIGIN = 0x69cc18, LENGTH = 0x69cc6c - 0x69cc18
  REPORT (rx) : ORIGIN = 0x69cc6c, LENGTH = 0x69cd58 - 0x69cc6c
  STANDBY (rx) : ORIGIN = 0x69cd58, LENGTH = 0x69cdf8 - 0x69cd58
  CALLBACK (rx) : ORIGIN = 0x69cf84, LENGTH = 0x69cfa4 - 0x69cf84
  INNER (rx) : ORIGIN = 0x6b0650, LENGTH = 0x6b0764 - 0x6b0650
  CREATE (rx) : ORIGIN = 0x6b0764, LENGTH = 0x6b090c - 0x6b0764
  SUBMIT (rx) : ORIGIN = 0x6b090c, LENGTH = 0x6b0aa8 - 0x6b090c
  CALL (rx) : ORIGIN = 0x6b0aa8, LENGTH = 0x6b0ae0 - 0x6b0aa8
  POST (rx) : ORIGIN = 0x6b0ae0, LENGTH = 0x6b0c3c - 0x6b0ae0
  CLEAN (rx) : ORIGIN = 0x6b0c3c, LENGTH = 0x6b0c6c - 0x6b0c3c
  BEGIN (rx) : ORIGIN = 0x6b0c6c, LENGTH = 0x6b0da8 - 0x6b0c6c
  END (rx) : ORIGIN = 0x6b0da8, LENGTH = 0x6b0e1c - 0x6b0da8
  COMPLETION (rx) : ORIGIN = 0x6b0e1c, LENGTH = 0x6b0e74 - 0x6b0e1c
  DUE4 (rx) : ORIGIN = 0x6b7a0c, LENGTH = 0x6b7a4c - 0x6b7a0c
  DUE3 (rx) : ORIGIN = 0x6b7a4c, LENGTH = 0x6b7a8c - 0x6b7a4c
  DUE2 (rx) : ORIGIN = 0x6b7a8c, LENGTH = 0x6b7acc - 0x6b7a8c
  DUE1 (rx) : ORIGIN = 0x6b7acc, LENGTH = 0x6b7b0c - 0x6b7acc
  DUE0 (rx) : ORIGIN = 0x6b7b0c, LENGTH = 0x6b7b4c - 0x6b7b0c
  SERVE (rx) : ORIGIN = 0x6b7b60, LENGTH = 0x6b7d7c - 0x6b7b60
  TASK (rx) : ORIGIN = 0x6b7d7c, LENGTH = 0x6b7db8 - 0x6b7d7c
  WORKER (rx) : ORIGIN = 0x6c6b5c, LENGTH = 0x6c6c3c - 0x6c6b5c
}

SECTIONS
{
  .interval : { KEEP(*(.text.xm1_interval_start)) *(.text.*5stock4tick) *(.text.*5stock20sleep_until_doorbell) *(.text.*5stock14set_completion) } > INTERVAL
  .start : { KEEP(*(.text.xm1_workers_start)) } > START
  .drivers : { KEEP(*(.text.xm1_drivers_start)) *(.rodata.*7DRIVERS) } > DRIVERS
  .check : { KEEP(*(.text.xm1_stack_check_tick)) } > CHECK
  .report : { KEEP(*(.text.xm1_exception_report)) } > REPORT
  .standby : { KEEP(*(.text.xm1_core1_standby)) } > STANDBY
  .callback : { KEEP(*(.text.xm1_set_exception_callback)) } > CALLBACK
  .inner : { *(.text.*5stock11clean_cache) *(.text.*5stock8job_done) *(.text.*5stock13job_forgotten) *(.text.*5stock16give_worker_back) } > INNER
  .create : { KEEP(*(.text.xm1_workers_create)) } > CREATE
  .submit : { KEEP(*(.text.xm1_job_submit)) *(.text.*5stock11take_worker) } > SUBMIT
  .call : { KEEP(*(.text.xm1_job_call)) } > CALL
  .post : { KEEP(*(.text.xm1_job_post)) *(.text.*5stock9hand_over) } > POST
  .clean : { KEEP(*(.text.xm1_job_clean_cache)) } > CLEAN
  .begin : { KEEP(*(.text.xm1_wait_begin)) *(.text.*5stock4hold) *(.text.*5stock3due) } > BEGIN
  .end : { KEEP(*(.text.xm1_wait_end)) } > END
  .completion : { KEEP(*(.text.xm1_wait_set_completion)) } > COMPLETION
  .due4 : { KEEP(*(.text.xm1_timer_4_due)) } > DUE4
  .due3 : { KEEP(*(.text.xm1_timer_3_due)) } > DUE3
  .due2 : { KEEP(*(.text.xm1_timer_2_due)) } > DUE2
  .due1 : { KEEP(*(.text.xm1_timer_1_due)) } > DUE1
  .due0 : { KEEP(*(.text.xm1_timer_0_due)) } > DUE0
  .serve : { *(.text.*5stock12serve_timers) } > SERVE
  .task : { KEEP(*(.text.xm1_timer_task)) } > TASK
  .worker : { *(.text.*5stock6worker) } > WORKER
  .rest : { *(.text .text.* .rodata .rodata.*) } > INTERVAL
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > INTERVAL
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(SIZEOF(.forbidden) == 0, "writable data")
ASSERT(xm1_interval_start == 0x64dc9c && xm1_workers_start == 0x69ca24 && xm1_drivers_start == 0x69ca44 && xm1_stack_check_tick == 0x69cc18 && xm1_exception_report == 0x69cc6c && xm1_core1_standby == 0x69cd58 && xm1_set_exception_callback == 0x69cf84 && xm1_workers_create == 0x6b0764 && xm1_job_submit == 0x6b090c && xm1_job_call == 0x6b0aa8 && xm1_job_post == 0x6b0ae0 && xm1_job_clean_cache == 0x6b0c3c && xm1_wait_begin == 0x6b0c6c && xm1_wait_end == 0x6b0da8 && xm1_wait_set_completion == 0x6b0e1c && xm1_timer_task == 0x6b7d7c && xm1_timer_0_due == 0x6b7b0c && xm1_timer_1_due == 0x6b7acc && xm1_timer_2_due == 0x6b7a8c && xm1_timer_3_due == 0x6b7a4c && xm1_timer_4_due == 0x6b7a0c, "an entry has moved")
