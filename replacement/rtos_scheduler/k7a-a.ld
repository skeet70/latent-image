/* K7a loader A: S3a, S3b and S3c in their stock extents, one output section per contiguous run, and the count
   routines in K5's retired run after the enqueue stubs, [0x44810,0x448e4) and [0x448f4,0x449c0). */
ENTRY(xm1_s3a_exit_task)

MEMORY {
  exception (rx) : ORIGIN = 0x441b4, LENGTH = 0x164
  note (rx) : ORIGIN = 0x44810, LENGTH = 0xd4
  gate (rx) : ORIGIN = 0x448f4, LENGTH = 0xcc
  activation (rx) : ORIGIN = 0x44f2c, LENGTH = 0x5c4
  priority_sleep (rx) : ORIGIN = 0x45b40, LENGTH = 0x314
  wake (rx) : ORIGIN = 0x46004, LENGTH = 0x530
  suspension (rx) : ORIGIN = 0x46a00, LENGTH = 0x448
  exception_services (rx) : ORIGIN = 0x46fcc, LENGTH = 0x574
  rotation (rx) : ORIGIN = 0x4c28c, LENGTH = 0x394
  dispatch (rx) : ORIGIN = 0x4c9dc, LENGTH = 0x1fc
}

s3a_stock_remove = 0x43d20;
s3a_stock_reset = 0x43dd0;
s3a_stock_prepare = 0x43f70;
s3a_stock_rotate = 0x44134;
s3a_stock_notify = 0x44018;
s3a_stock_save = 0x43640;
s3a_stock_discard = 0x43688;
s3a_stock_discard_returning = 0x43688;
s3b_prepare = 0x43f70;
s3b_release_wait = 0x44568;
s3b_notify = 0x44018;
s3b_switch = 0x43640;
s3c_remove = 0x43d20;
s3c_insert = 0x43ca4;
s3c_notify = 0x44018;
s3c_switch = 0x43640;

SECTIONS {
  .exception : {
    KEEP(*(.text.s3c_exception_loop))
    __exception_loop_end = .;
    . = 0x44288; KEEP(*(.text.s3c_exception_delivery))
    __exception_delivery_end = .;
    . = 0x44318;
  } > exception =0xf000f0e7
  .note : {
    KEEP(*(.text.k7a_note))
    __note_end = .;
    . = 0x448e4;
  } > note =0xf000f0e7
  .gate : {
    KEEP(*(.text.k7a_gate))
    __gate_end = .;
    . = 0x449c0;
  } > gate =0xf000f0e7
  .activation : {
    KEEP(*(.text.s3b_activate))
    __activate_end = .;
    . = 0x450f0; KEEP(*(.text.s3b_interrupt_activate))
    __interrupt_activate_end = .;
    . = 0x45270; KEEP(*(.text.s3b_cancel_activation))
    __cancel_activation_end = .;
    . = 0x453f0; KEEP(*(.text.s3a_exit))
    __exit_end = .;
    . = 0x454f0;
  } > activation =0xf000f0e7
  .priority_sleep : {
    KEEP(*(.text.s3c_get_priority))
    __get_priority_end = .;
    . = 0x45cd4; KEEP(*(.text.s3c_sleep))
    __sleep_end = .;
    . = 0x45e54;
  } > priority_sleep =0xf000f0e7
  .wake : {
    KEEP(*(.text.s3b_wake))
    __wake_end = .;
    . = 0x46200; KEEP(*(.text.s3b_interrupt_wake))
    __interrupt_wake_end = .;
    . = 0x46398; KEEP(*(.text.s3b_cancel_wake))
    __cancel_wake_end = .;
    . = 0x46534;
  } > wake =0xf000f0e7
  .suspension : {
    KEEP(*(.text.s3c_suspend))
    __suspend_end = .;
    . = 0x46c80; KEEP(*(.text.s3c_resume))
    __resume_end = .;
    . = 0x46e38; KEEP(*(.text.s3c_force_resume))
    __force_resume_end = .;
    . = 0x46e48;
  } > suspension =0xf000f0e7
  .exception_services : {
    KEEP(*(.text.s3c_raise))
    __raise_end = .;
    . = 0x471b0; KEEP(*(.text.s3c_interrupt_raise))
    __interrupt_raise_end = .;
    . = 0x47354; KEEP(*(.text.s3c_disable_exception))
    __disable_exception_end = .;
    . = 0x47428; KEEP(*(.text.s3c_enable_exception))
    __enable_exception_end = .;
    . = 0x47540;
  } > exception_services =0xf000f0e7
  .rotation : {
    KEEP(*(.text.s3a_rotate))
    __rotate_end = .;
    . = 0x4c36c; KEEP(*(.text.s3a_irotate))
    __irotate_end = .;
    . = 0x4c434; KEEP(*(.text.s3a_crotate))
    __crotate_end = .;
    . = 0x4c530; KEEP(*(.text.s3a_icrotate))
    __icrotate_end = .;
    . = 0x4c620;
  } > rotation =0xf000f0e7
  .dispatch : {
    KEEP(*(.text.s3a_disable))
    __disable_end = .;
    . = 0x4cac0; KEEP(*(.text.s3a_enable))
    __enable_end = .;
    . = 0x4cbd8;
  } > dispatch =0xf000f0e7
  .forbidden (NOLOAD) : { *(.text .text.* .rodata .rodata.* .data .data.* .bss .bss.* COMMON) } > note
  .ARM.attributes 0 : { *(.ARM.attributes) }
  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx .ARM.exidx.* .ARM.extab .ARM.extab.* .comment .note .note.*) }
}

ASSERT(s3c_exception_loop == 0x441b4 && __exception_loop_end <= 0x44288, "exception loop leaves its stock extent")
ASSERT(s3c_exception_delivery == 0x44288 && __exception_delivery_end <= 0x44318, "exception delivery leaves its stock extent")
ASSERT(xm1_k7a_note == 0x44810 && __note_end <= 0x448e4, "the count routine leaves K5's retired run")
ASSERT(xm1_k7a_gate == 0x448f4 && __gate_end <= 0x449c0, "the gate-row routine leaves K5's retired run")
ASSERT(xm1_s3b_activate == 0x44f2c && __activate_end <= 0x450f0, "+0xc leaves its stock extent")
ASSERT(xm1_s3b_interrupt_activate == 0x450f0 && __interrupt_activate_end <= 0x45270, "+0x8 leaves its stock extent")
ASSERT(xm1_s3b_cancel_activation == 0x45270 && __cancel_activation_end <= 0x453f0, "+0x10 leaves its stock extent")
ASSERT(xm1_s3a_exit_task == 0x453f0 && __exit_end <= 0x454f0, "+0x14 leaves its stock extent")
ASSERT(s3c_get_priority == 0x45b40 && __get_priority_end <= 0x45cd4, "+0x20 leaves its stock extent")
ASSERT(s3c_sleep == 0x45cd4 && __sleep_end <= 0x45e54, "+0x24 leaves its stock extent")
ASSERT(xm1_s3b_wake == 0x46004 && __wake_end <= 0x46200, "+0x2c leaves its stock extent")
ASSERT(xm1_s3b_interrupt_wake == 0x46200 && __interrupt_wake_end <= 0x46398, "+0x30 leaves its stock extent")
ASSERT(xm1_s3b_cancel_wake == 0x46398 && __cancel_wake_end <= 0x46534, "+0x34 leaves its stock extent")
ASSERT(s3c_suspend == 0x46a00 && __suspend_end <= 0x46c80, "+0x40 leaves its stock extent")
ASSERT(s3c_resume == 0x46c80 && __resume_end <= 0x46e38, "+0x44 leaves its stock extent")
ASSERT(s3c_force_resume == 0x46e38 && __force_resume_end <= 0x46e48, "+0x48 leaves its stock extent")
ASSERT(s3c_raise == 0x46fcc && __raise_end <= 0x471b0, "+0x50 leaves its stock extent")
ASSERT(s3c_interrupt_raise == 0x471b0 && __interrupt_raise_end <= 0x47354, "+0x54 leaves its stock extent")
ASSERT(s3c_disable_exception == 0x47354 && __disable_exception_end <= 0x47428, "+0x58 leaves its stock extent")
ASSERT(s3c_enable_exception == 0x47428 && __enable_exception_end <= 0x47540, "+0x5c leaves its stock extent")
ASSERT(xm1_s3a_rotate_ready == 0x4c28c && __rotate_end <= 0x4c36c, "+0x11c leaves its stock extent")
ASSERT(xm1_s3a_interrupt_rotate_ready == 0x4c36c && __irotate_end <= 0x4c434, "+0x124 leaves its stock extent")
ASSERT(xm1_s3a_core_rotate_ready == 0x4c434 && __crotate_end <= 0x4c530, "+0x118 leaves its stock extent")
ASSERT(xm1_s3a_interrupt_core_rotate_ready == 0x4c530 && __icrotate_end <= 0x4c620, "+0x120 leaves its stock extent")
ASSERT(xm1_s3a_disable_dispatch == 0x4c9dc && __disable_end <= 0x4cac0, "+0x140 leaves its stock extent")
ASSERT(xm1_s3a_enable_dispatch == 0x4cac0 && __enable_end <= 0x4cbd8, "+0x144 leaves its stock extent")
ASSERT(SIZEOF(.forbidden) == 0, "unplaced code, rodata or writable data")
