/* K4 loader A: each flag entry a veneer at its stock address over the retired runs, filled with udf, and the flat
   bodies in the fixed bank. One output section per run. The service run starts at the retired pattern check
   0x480cc. */
ENTRY(xm1_rtos_flag_set)

MEMORY {
  flag_service (rx) : ORIGIN = 0x480cc, LENGTH = 0xd6c
  flag_config (rx) : ORIGIN = 0x4d39c, LENGTH = 0x100
  bank (rx) : ORIGIN = 0xb1b000, LENGTH = 0x3000
}

INCLUDE k4-a-seams.ld

SECTIONS {
  .flag_service : {
    . = 0x4813c; KEEP(*(.text.flag_set))
    __flag_set_end = .;
    . = 0x4839c; KEEP(*(.text.flag_iset))
    __flag_iset_end = .;
    . = 0x485c0; KEEP(*(.text.flag_clear))
    __flag_clear_end = .;
    . = 0x486f8; KEEP(*(.text.flag_wait))
    __flag_wait_end = .;
    . = 0x489ac; KEEP(*(.text.flag_poll))
    __flag_poll_end = .;
    . = 0x48b30; KEEP(*(.text.flag_timed_wait))
    __flag_timed_wait_end = .;
    . = 0x48e38;
  } > flag_service =0xf000f0e7
  .flag_config : {
    KEEP(*(.text.flag_create))
    __flag_create_end = .;
    . = 0x4d434; KEEP(*(.text.flag_delete))
    __flag_delete_end = .;
    . = 0x4d49c;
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

ASSERT(xm1_rtos_flag_set == 0x4813c, "set entry moved")
ASSERT(__flag_set_end <= 0x4839c, "set veneer exceeds its stock extent")
ASSERT(xm1_rtos_flag_interrupt_set == 0x4839c, "interrupt set entry moved")
ASSERT(__flag_iset_end <= 0x485c0, "interrupt set veneer exceeds its stock extent")
ASSERT(xm1_rtos_flag_clear == 0x485c0, "clear entry moved")
ASSERT(__flag_clear_end <= 0x486f8, "clear veneer exceeds its stock extent")
ASSERT(xm1_rtos_flag_wait == 0x486f8, "wait entry moved")
ASSERT(__flag_wait_end <= 0x489ac, "wait veneer exceeds its stock extent")
ASSERT(xm1_rtos_flag_poll == 0x489ac, "poll entry moved")
ASSERT(__flag_poll_end <= 0x48b30, "poll veneer exceeds its stock extent")
ASSERT(xm1_rtos_flag_timed_wait == 0x48b30, "timed wait entry moved")
ASSERT(__flag_timed_wait_end <= 0x48e38, "timed wait veneer exceeds its stock extent")
ASSERT(xm1_rtos_flag_create == 0x4d39c, "create entry moved")
ASSERT(__flag_create_end <= 0x4d434, "create veneer exceeds its stock extent")
ASSERT(xm1_rtos_flag_delete == 0x4d434, "delete entry moved")
ASSERT(__flag_delete_end <= 0x4d49c, "delete veneer exceeds its stock extent")
ASSERT(SIZEOF(.forbidden) == 0, "writable data present")
