/* K4 loader B: each flag entry a veneer at its stock address over the retired runs, filled with udf. The service run
   starts at the retired pattern check 0xd808c.
   `bank` holds the bodies, in domain B's bank. */
ENTRY(xm1_rtos_flag_set)

MEMORY {
  flag_service (rx) : ORIGIN = 0xd808c, LENGTH = 0xd6c
  flag_config (rx) : ORIGIN = 0xdd360, LENGTH = 0x100
  /* A native control longer than its unit's run gives its own. */
  bank (rx) : ORIGIN = DEFINED(__control_bank) ? __control_bank : 0xb30460, LENGTH = DEFINED(__control_bank) ? 0x3000 : 0x2190
}

INCLUDE k4-b-seams.ld

SECTIONS {
  .flag_service : {
    . = 0xd80fc; KEEP(*(.text.flag_set))
    __flag_set_end = .;
    . = 0xd835c; KEEP(*(.text.flag_iset))
    __flag_iset_end = .;
    . = 0xd8580; KEEP(*(.text.flag_clear))
    __flag_clear_end = .;
    . = 0xd86b8; KEEP(*(.text.flag_wait))
    __flag_wait_end = .;
    . = 0xd896c; KEEP(*(.text.flag_poll))
    __flag_poll_end = .;
    . = 0xd8af0; KEEP(*(.text.flag_timed_wait))
    __flag_timed_wait_end = .;
    . = 0xd8df8;
  } > flag_service =0xf000f0e7
  .flag_config : {
    KEEP(*(.text.flag_create))
    __flag_create_end = .;
    . = 0xdd3f8; KEEP(*(.text.flag_delete))
    __flag_delete_end = .;
    . = 0xdd460;
  } > flag_config =0xf000f0e7
  .bank : {
    __k4_bank_start = .;
    *(.text .text.*)
    *(.rodata .rodata.*)
    __k4_bank_end = .;
  } > bank =0xf000f0e7
  .forbidden (NOLOAD) : { *(.data .data.* .bss .bss.* COMMON) } > bank
  .ARM.attributes 0 : { *(.ARM.attributes) }
  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx .ARM.exidx.* .ARM.extab .ARM.extab.* .comment .note .note.*) }
}

ASSERT(xm1_rtos_flag_set == 0xd80fc, "set entry moved")
ASSERT(__flag_set_end <= 0xd835c, "set veneer exceeds its stock extent")
ASSERT(xm1_rtos_flag_interrupt_set == 0xd835c, "interrupt set entry moved")
ASSERT(__flag_iset_end <= 0xd8580, "interrupt set veneer exceeds its stock extent")
ASSERT(xm1_rtos_flag_clear == 0xd8580, "clear entry moved")
ASSERT(__flag_clear_end <= 0xd86b8, "clear veneer exceeds its stock extent")
ASSERT(xm1_rtos_flag_wait == 0xd86b8, "wait entry moved")
ASSERT(__flag_wait_end <= 0xd896c, "wait veneer exceeds its stock extent")
ASSERT(xm1_rtos_flag_poll == 0xd896c, "poll entry moved")
ASSERT(__flag_poll_end <= 0xd8af0, "poll veneer exceeds its stock extent")
ASSERT(xm1_rtos_flag_timed_wait == 0xd8af0, "timed wait entry moved")
ASSERT(__flag_timed_wait_end <= 0xd8df8, "timed wait veneer exceeds its stock extent")
ASSERT(xm1_rtos_flag_create == 0xdd360, "create entry moved")
ASSERT(__flag_create_end <= 0xdd3f8, "create veneer exceeds its stock extent")
ASSERT(xm1_rtos_flag_delete == 0xdd3f8, "delete entry moved")
ASSERT(__flag_delete_end <= 0xdd460, "delete veneer exceeds its stock extent")
ASSERT(SIZEOF(.forbidden) == 0, "writable data present")
