/* K7b loader A: a veneer at each of the eight S3d and tick-callback entries, udf over the rest of their stock
   extents and over the retired forced-release core 0x446fc and requeue leaf 0x449c0, the delay body in place after
   its veneer, and every other body in the bank above the counter pages. One output section per contiguous run. */
ENTRY(s3d_terminate)

MEMORY {
  timeout (rx) : ORIGIN = 0x44318, LENGTH = 0x1cc
  delay_callback (rx) : ORIGIN = 0x44634, LENGTH = 0x110
  requeue (rx) : ORIGIN = 0x449c0, LENGTH = 0x90
  terminate_priority (rx) : ORIGIN = 0x454f0, LENGTH = 0x650
  timed_sleep (rx) : ORIGIN = 0x45e54, LENGTH = 0x1b0
  release (rx) : ORIGIN = 0x46534, LENGTH = 0x4cc
  delay (rx) : ORIGIN = 0x46e48, LENGTH = 0x184
  bank (rx) : ORIGIN = 0xb21000, LENGTH = 0x2000
}

s3d_remove_ready = 0x43d20;
s3d_insert_ready = 0x43ca4;
s3d_reset_task = 0x43dd0;
s3d_restart_task = 0x43f70;
s3d_notify_dispatch = 0x44018;
s3d_switch = 0x43640;
s3d_timer_insert = 0x44c60;
s3d_timer_remove = 0x44ca8;

SECTIONS {
  .timeout : {
    KEEP(*(.text.scheduler_timeout_entry))
    . = 0x444e4;
  } > timeout =0xf000f0e7
  .delay_callback : {
    KEEP(*(.text.scheduler_delay_completion_entry))
    . = 0x44744;
  } > delay_callback =0xf000f0e7
  .requeue : {
    __requeue_retired = .;
    . = 0x44a50;
  } > requeue =0xf000f0e7
  .terminate_priority : {
    KEEP(*(.text.s3d_terminate_entry))
    . = 0x4582c; KEEP(*(.text.s3d_change_priority_entry))
    . = 0x45b40;
  } > terminate_priority =0xf000f0e7
  .timed_sleep : {
    KEEP(*(.text.s3d_timed_sleep_entry))
    . = 0x46004;
  } > timed_sleep =0xf000f0e7
  .release : {
    KEEP(*(.text.s3d_release_wait_entry))
    . = 0x467b4; KEEP(*(.text.s3d_interrupt_release_wait_entry))
    . = 0x46a00;
  } > release =0xf000f0e7
  .delay : {
    KEEP(*(.text.s3d_delay_entry))
    KEEP(*(.text.s3d_delay_body))
    __delay_body_end = .;
    . = 0x46fcc;
  } > delay =0xf000f0e7
  .bank : {
    __k7b_bank_start = .;
    KEEP(*(.text.s3d_terminate_body))
    KEEP(*(.text.s3d_change_priority_body))
    KEEP(*(.text.s3d_timed_sleep_body))
    KEEP(*(.text.s3d_release_wait_body))
    KEEP(*(.text.s3d_interrupt_release_wait_body))
    KEEP(*(.text.scheduler_timeout_body))
    KEEP(*(.text.scheduler_delay_completion_body))
    *(.text .text.*)
    *(.rodata .rodata.*)
    __k7b_bank_end = .;
  } > bank =0xf000f0e7
  .forbidden (NOLOAD) : { *(.data .data.* .bss .bss.* COMMON) } > bank
  .ARM.attributes 0 : { *(.ARM.attributes) }
  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx .ARM.exidx.* .ARM.extab .ARM.extab.* .comment .note .note.*) }
}

ASSERT(xm1_rtos_scheduler_timeout == 0x44318, "timeout callback entry moved")
ASSERT(xm1_rtos_scheduler_delay_completion == 0x44634, "delay callback entry moved")
ASSERT(s3d_terminate == 0x454f0, "+0x18 entry moved")
ASSERT(s3d_change_priority == 0x4582c, "+0x1c entry moved")
ASSERT(s3d_timed_sleep == 0x45e54, "+0x28 entry moved")
ASSERT(s3d_release_wait == 0x46534, "+0x38 entry moved")
ASSERT(s3d_interrupt_release_wait == 0x467b4, "+0x3c entry moved")
ASSERT(s3d_delay == 0x46e48 && s3d_delay_body == 0x46e4c, "+0x4c entry or its in-place body moved")
ASSERT(__delay_body_end <= 0x46fcc, "+0x4c body leaves its stock extent")
ASSERT(__k7b_bank_end <= 0xb23000, "the K7b bank body leaves its run")
ASSERT(SIZEOF(.forbidden) == 0, "writable data present")
