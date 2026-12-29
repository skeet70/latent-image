/* K7a loader B: S3a, S3b and S3c in their stock extents, one output section per contiguous run.
   `harness` holds the count routine where the native harness maps it. It is not a placement: a stage reads `.bank` and
   `*_bank_start`, which this link does not define. */
ENTRY(xm1_s3a_exit_task)

MEMORY {
  exception (rx) : ORIGIN = 0xd4174, LENGTH = 0x164
  activation (rx) : ORIGIN = 0xd4eec, LENGTH = 0x5c4
  priority_sleep (rx) : ORIGIN = 0xd5b00, LENGTH = 0x314
  wake (rx) : ORIGIN = 0xd5fc4, LENGTH = 0x530
  suspension (rx) : ORIGIN = 0xd69c0, LENGTH = 0x448
  exception_services (rx) : ORIGIN = 0xd6f8c, LENGTH = 0x574
  rotation (rx) : ORIGIN = 0xdc24c, LENGTH = 0x394
  dispatch (rx) : ORIGIN = 0xdc99c, LENGTH = 0x1fc
  harness (rx) : ORIGIN = 0xbe0000, LENGTH = 0x100
}

s3a_stock_remove = 0xd3cdc;
s3a_stock_reset = 0xd3d8c;
s3a_stock_prepare = 0xd3f2c;
s3a_stock_rotate = 0xd40f4;
s3a_stock_notify = 0xd3fd4;
s3a_stock_save = 0xd3640;
s3a_stock_discard = 0xd3688;
s3a_stock_discard_returning = 0xd3688;
s3b_prepare = 0xd3f2c;
s3b_release_wait = 0xd4528;
s3b_notify = 0xd3fd4;
s3b_switch = 0xd3640;
s3c_remove = 0xd3cdc;
s3c_insert = 0xd3c60;
s3c_notify = 0xd3fd4;
s3c_switch = 0xd3640;

SECTIONS {
  .exception : {
    KEEP(*(.text.s3c_exception_loop))
    __exception_loop_end = .;
    . = 0xd4248; KEEP(*(.text.s3c_exception_delivery))
    __exception_delivery_end = .;
    . = 0xd42d8;
  } > exception =0xf000f0e7
  .harness : {
    __k7a_harness_start = .;
    KEEP(*(.text.k7a_note))
    __k7a_harness_end = .;
  } > harness =0xf000f0e7
  .activation : {
    KEEP(*(.text.s3b_activate))
    __activate_end = .;
    . = 0xd50b0; KEEP(*(.text.s3b_interrupt_activate))
    __interrupt_activate_end = .;
    . = 0xd5230; KEEP(*(.text.s3b_cancel_activation))
    __cancel_activation_end = .;
    . = 0xd53b0; KEEP(*(.text.s3a_exit))
    __exit_end = .;
    . = 0xd54b0;
  } > activation =0xf000f0e7
  .priority_sleep : {
    KEEP(*(.text.s3c_get_priority))
    __get_priority_end = .;
    . = 0xd5c94; KEEP(*(.text.s3c_sleep))
    __sleep_end = .;
    . = 0xd5e14;
  } > priority_sleep =0xf000f0e7
  .wake : {
    KEEP(*(.text.s3b_wake))
    __wake_end = .;
    . = 0xd61c0; KEEP(*(.text.s3b_interrupt_wake))
    __interrupt_wake_end = .;
    . = 0xd6358; KEEP(*(.text.s3b_cancel_wake))
    __cancel_wake_end = .;
    . = 0xd64f4;
  } > wake =0xf000f0e7
  .suspension : {
    KEEP(*(.text.s3c_suspend))
    __suspend_end = .;
    . = 0xd6c40; KEEP(*(.text.s3c_resume))
    __resume_end = .;
    . = 0xd6df8; KEEP(*(.text.s3c_force_resume))
    __force_resume_end = .;
    . = 0xd6e08;
  } > suspension =0xf000f0e7
  .exception_services : {
    KEEP(*(.text.s3c_raise))
    __raise_end = .;
    . = 0xd7170; KEEP(*(.text.s3c_interrupt_raise))
    __interrupt_raise_end = .;
    . = 0xd7314; KEEP(*(.text.s3c_disable_exception))
    __disable_exception_end = .;
    . = 0xd73e8; KEEP(*(.text.s3c_enable_exception))
    __enable_exception_end = .;
    . = 0xd7500;
  } > exception_services =0xf000f0e7
  .rotation : {
    KEEP(*(.text.s3a_rotate))
    __rotate_end = .;
    . = 0xdc32c; KEEP(*(.text.s3a_irotate))
    __irotate_end = .;
    . = 0xdc3f4; KEEP(*(.text.s3a_crotate))
    __crotate_end = .;
    . = 0xdc4f0; KEEP(*(.text.s3a_icrotate))
    __icrotate_end = .;
    . = 0xdc5e0;
  } > rotation =0xf000f0e7
  .dispatch : {
    KEEP(*(.text.s3a_disable))
    __disable_end = .;
    . = 0xdca80; KEEP(*(.text.s3a_enable))
    __enable_end = .;
    . = 0xdcb98;
  } > dispatch =0xf000f0e7
  .forbidden (NOLOAD) : { *(.text .text.* .rodata .rodata.* .data .data.* .bss .bss.* COMMON) } > harness
  .ARM.attributes 0 : { *(.ARM.attributes) }
  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx .ARM.exidx.* .ARM.extab .ARM.extab.* .comment .note .note.*) }
}

ASSERT(s3c_exception_loop == 0xd4174 && __exception_loop_end <= 0xd4248, "exception loop leaves its stock extent")
ASSERT(s3c_exception_delivery == 0xd4248 && __exception_delivery_end <= 0xd42d8, "exception delivery leaves its stock extent")
ASSERT(xm1_s3b_activate == 0xd4eec && __activate_end <= 0xd50b0, "+0xc leaves its stock extent")
ASSERT(xm1_s3b_interrupt_activate == 0xd50b0 && __interrupt_activate_end <= 0xd5230, "+0x8 leaves its stock extent")
ASSERT(xm1_s3b_cancel_activation == 0xd5230 && __cancel_activation_end <= 0xd53b0, "+0x10 leaves its stock extent")
ASSERT(xm1_s3a_exit_task == 0xd53b0 && __exit_end <= 0xd54b0, "+0x14 leaves its stock extent")
ASSERT(s3c_get_priority == 0xd5b00 && __get_priority_end <= 0xd5c94, "+0x20 leaves its stock extent")
ASSERT(s3c_sleep == 0xd5c94 && __sleep_end <= 0xd5e14, "+0x24 leaves its stock extent")
ASSERT(xm1_s3b_wake == 0xd5fc4 && __wake_end <= 0xd61c0, "+0x2c leaves its stock extent")
ASSERT(xm1_s3b_interrupt_wake == 0xd61c0 && __interrupt_wake_end <= 0xd6358, "+0x30 leaves its stock extent")
ASSERT(xm1_s3b_cancel_wake == 0xd6358 && __cancel_wake_end <= 0xd64f4, "+0x34 leaves its stock extent")
ASSERT(s3c_suspend == 0xd69c0 && __suspend_end <= 0xd6c40, "+0x40 leaves its stock extent")
ASSERT(s3c_resume == 0xd6c40 && __resume_end <= 0xd6df8, "+0x44 leaves its stock extent")
ASSERT(s3c_force_resume == 0xd6df8 && __force_resume_end <= 0xd6e08, "+0x48 leaves its stock extent")
ASSERT(s3c_raise == 0xd6f8c && __raise_end <= 0xd7170, "+0x50 leaves its stock extent")
ASSERT(s3c_interrupt_raise == 0xd7170 && __interrupt_raise_end <= 0xd7314, "+0x54 leaves its stock extent")
ASSERT(s3c_disable_exception == 0xd7314 && __disable_exception_end <= 0xd73e8, "+0x58 leaves its stock extent")
ASSERT(s3c_enable_exception == 0xd73e8 && __enable_exception_end <= 0xd7500, "+0x5c leaves its stock extent")
ASSERT(xm1_s3a_rotate_ready == 0xdc24c && __rotate_end <= 0xdc32c, "+0x11c leaves its stock extent")
ASSERT(xm1_s3a_interrupt_rotate_ready == 0xdc32c && __irotate_end <= 0xdc3f4, "+0x124 leaves its stock extent")
ASSERT(xm1_s3a_core_rotate_ready == 0xdc3f4 && __crotate_end <= 0xdc4f0, "+0x118 leaves its stock extent")
ASSERT(xm1_s3a_interrupt_core_rotate_ready == 0xdc4f0 && __icrotate_end <= 0xdc5e0, "+0x120 leaves its stock extent")
ASSERT(xm1_s3a_disable_dispatch == 0xdc99c && __disable_end <= 0xdca80, "+0x140 leaves its stock extent")
ASSERT(xm1_s3a_enable_dispatch == 0xdca80 && __enable_end <= 0xdcb98, "+0x144 leaves its stock extent")
ASSERT(SIZEOF(.forbidden) == 0, "unplaced code, rodata or writable data")
