/* K7b loader B: a veneer at each of the eight S3d and tick-callback entries, udf over the rest of their stock extents
   and over the retired forced-release core 0xd46bc and requeue leaf 0xd4980.
   `harness` holds the bodies where the native harness maps them. It is not a placement: a stage reads `.bank` and
   `*_bank_start`, which this link does not define. */
ENTRY(s3d_terminate)

MEMORY {
  timeout (rx) : ORIGIN = 0xd42d8, LENGTH = 0x1cc
  delay_callback (rx) : ORIGIN = 0xd45f4, LENGTH = 0x110
  requeue (rx) : ORIGIN = 0xd4980, LENGTH = 0x90
  terminate_priority (rx) : ORIGIN = 0xd54b0, LENGTH = 0x650
  timed_sleep (rx) : ORIGIN = 0xd5e14, LENGTH = 0x1b0
  release (rx) : ORIGIN = 0xd64f4, LENGTH = 0x4cc
  delay (rx) : ORIGIN = 0xd6e08, LENGTH = 0x184
  harness (rx) : ORIGIN = 0xbe4000, LENGTH = 0x2000
}

s3d_remove_ready = 0xd3cdc;
s3d_insert_ready = 0xd3c60;
s3d_reset_task = 0xd3d8c;
s3d_restart_task = 0xd3f2c;
s3d_notify_dispatch = 0xd3fd4;
s3d_switch = 0xd3640;
s3d_timer_insert = 0xd4c20;
s3d_timer_remove = 0xd4c68;

SECTIONS {
  .timeout : {
    KEEP(*(.text.scheduler_timeout_entry))
    . = 0xd44a4;
  } > timeout =0xf000f0e7
  .delay_callback : {
    KEEP(*(.text.scheduler_delay_completion_entry))
    . = 0xd4704;
  } > delay_callback =0xf000f0e7
  .requeue : {
    __requeue_retired = .;
    . = 0xd4a10;
  } > requeue =0xf000f0e7
  .terminate_priority : {
    KEEP(*(.text.s3d_terminate_entry))
    . = 0xd57ec; KEEP(*(.text.s3d_change_priority_entry))
    . = 0xd5b00;
  } > terminate_priority =0xf000f0e7
  .timed_sleep : {
    KEEP(*(.text.s3d_timed_sleep_entry))
    . = 0xd5fc4;
  } > timed_sleep =0xf000f0e7
  .release : {
    KEEP(*(.text.s3d_release_wait_entry))
    . = 0xd6774; KEEP(*(.text.s3d_interrupt_release_wait_entry))
    . = 0xd69c0;
  } > release =0xf000f0e7
  .delay : {
    KEEP(*(.text.s3d_delay_entry))
    . = 0xd6f8c;
  } > delay =0xf000f0e7
  .harness : {
    __k7b_harness_start = .;
    KEEP(*(.text.s3d_terminate_body))
    KEEP(*(.text.s3d_change_priority_body))
    KEEP(*(.text.s3d_timed_sleep_body))
    KEEP(*(.text.s3d_release_wait_body))
    KEEP(*(.text.s3d_interrupt_release_wait_body))
    KEEP(*(.text.s3d_delay_body))
    KEEP(*(.text.scheduler_timeout_body))
    KEEP(*(.text.scheduler_delay_completion_body))
    *(.text .text.*)
    *(.rodata .rodata.*)
    __k7b_harness_end = .;
  } > harness =0xf000f0e7
  .forbidden (NOLOAD) : { *(.data .data.* .bss .bss.* COMMON) } > harness
  .ARM.attributes 0 : { *(.ARM.attributes) }
  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx .ARM.exidx.* .ARM.extab .ARM.extab.* .comment .note .note.*) }
}

ASSERT(xm1_rtos_scheduler_timeout == 0xd42d8, "timeout callback entry moved")
ASSERT(xm1_rtos_scheduler_delay_completion == 0xd45f4, "delay callback entry moved")
ASSERT(s3d_terminate == 0xd54b0, "+0x18 entry moved")
ASSERT(s3d_change_priority == 0xd57ec, "+0x1c entry moved")
ASSERT(s3d_timed_sleep == 0xd5e14, "+0x28 entry moved")
ASSERT(s3d_release_wait == 0xd64f4, "+0x38 entry moved")
ASSERT(s3d_interrupt_release_wait == 0xd6774, "+0x3c entry moved")
ASSERT(s3d_delay == 0xd6e08, "+0x4c entry moved")
ASSERT(__k7b_harness_end <= 0xbe6000, "the K7b harness body leaves its run")
ASSERT(SIZEOF(.forbidden) == 0, "writable data present")
