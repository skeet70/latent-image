/* K3 loader A: each semaphore entry a veneer at its stock address over the retired runs, filled with udf, and
   the flat bodies in the fixed bank. One output section per run. */
ENTRY(xm1_rtos_semaphore_signal)

MEMORY {
  sem_service (rx) : ORIGIN = 0x47604, LENGTH = 0xa40
  sem_config (rx) : ORIGIN = 0x4d2a8, LENGTH = 0xf4
  bank (rx) : ORIGIN = 0xb19000, LENGTH = 0x1000
}

INCLUDE k3-a-seams.ld

SECTIONS {
  .sem_service : {
    KEEP(*(.text.sem_signal))
    __sem_signal_end = .;
    . = 0x47844; KEEP(*(.text.sem_isignal))
    __sem_isignal_end = .;
    . = 0x47a54; KEEP(*(.text.sem_wait))
    __sem_wait_end = .;
    . = 0x47c94; KEEP(*(.text.sem_poll))
    __sem_poll_end = .;
    . = 0x47dd0; KEEP(*(.text.sem_timed_wait))
    __sem_timed_wait_end = .;
    . = 0x48044;
  } > sem_service =0xf000f0e7
  .sem_config : {
    KEEP(*(.text.sem_create))
    __sem_create_end = .;
    . = 0x4d338; KEEP(*(.text.sem_delete))
    __sem_delete_end = .;
    . = 0x4d39c;
  } > sem_config =0xf000f0e7
  .bank : {
    __k3_bank_start = .;
    *(.text .text.*)
    *(.rodata .rodata.*)
    __k3_bank_end = .;
  } > bank =0xf000f0e7
  .forbidden (NOLOAD) : { *(.data .data.* .bss .bss.* COMMON) } > bank
  .ARM.attributes 0 : { *(.ARM.attributes) }
  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx .ARM.exidx.* .ARM.extab .ARM.extab.* .comment .note .note.*) }
}

ASSERT(xm1_rtos_semaphore_signal == 0x47604, "signal entry moved")
ASSERT(__sem_signal_end <= 0x47844, "signal veneer exceeds its stock extent")
ASSERT(xm1_rtos_semaphore_interrupt_signal == 0x47844, "interrupt signal entry moved")
ASSERT(__sem_isignal_end <= 0x47a54, "interrupt signal veneer exceeds its stock extent")
ASSERT(xm1_rtos_semaphore_wait == 0x47a54, "wait entry moved")
ASSERT(__sem_wait_end <= 0x47c94, "wait veneer exceeds its stock extent")
ASSERT(xm1_rtos_semaphore_poll == 0x47c94, "poll entry moved")
ASSERT(__sem_poll_end <= 0x47dd0, "poll veneer exceeds its stock extent")
ASSERT(xm1_rtos_semaphore_timed_wait == 0x47dd0, "timed wait entry moved")
ASSERT(__sem_timed_wait_end <= 0x48044, "timed wait veneer exceeds its stock extent")
ASSERT(xm1_rtos_semaphore_create == 0x4d2a8, "create entry moved")
ASSERT(__sem_create_end <= 0x4d338, "create veneer exceeds its stock extent")
ASSERT(xm1_rtos_semaphore_delete == 0x4d338, "delete entry moved")
ASSERT(__sem_delete_end <= 0x4d39c, "delete veneer exceeds its stock extent")
ASSERT(SIZEOF(.forbidden) == 0, "writable data present")
