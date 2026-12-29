/* K3 loader B: each semaphore entry a veneer at its stock address over the retired runs, filled with udf.
   `harness` holds the bodies where the native harness maps them. It is not a placement: a stage reads `.bank` and
   `*_bank_start`, which this link does not define. */
ENTRY(xm1_rtos_semaphore_signal)

MEMORY {
  sem_service (rx) : ORIGIN = 0xd75c4, LENGTH = 0xa40
  sem_config (rx) : ORIGIN = 0xdd26c, LENGTH = 0xf4
  harness (rx) : ORIGIN = 0xbc8000, LENGTH = 0x1000
}

INCLUDE k3-b-seams.ld

SECTIONS {
  .sem_service : {
    KEEP(*(.text.sem_signal))
    __sem_signal_end = .;
    . = 0xd7804; KEEP(*(.text.sem_isignal))
    __sem_isignal_end = .;
    . = 0xd7a14; KEEP(*(.text.sem_wait))
    __sem_wait_end = .;
    . = 0xd7c54; KEEP(*(.text.sem_poll))
    __sem_poll_end = .;
    . = 0xd7d90; KEEP(*(.text.sem_timed_wait))
    __sem_timed_wait_end = .;
    . = 0xd8004;
  } > sem_service =0xf000f0e7
  .sem_config : {
    KEEP(*(.text.sem_create))
    __sem_create_end = .;
    . = 0xdd2fc; KEEP(*(.text.sem_delete))
    __sem_delete_end = .;
    . = 0xdd360;
  } > sem_config =0xf000f0e7
  .harness : {
    __k3_harness_start = .;
    *(.text .text.*)
    *(.rodata .rodata.*)
    __k3_harness_end = .;
  } > harness =0xf000f0e7
  .forbidden (NOLOAD) : { *(.data .data.* .bss .bss.* COMMON) } > harness
  .ARM.attributes 0 : { *(.ARM.attributes) }
  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx .ARM.exidx.* .ARM.extab .ARM.extab.* .comment .note .note.*) }
}

ASSERT(xm1_rtos_semaphore_signal == 0xd75c4, "signal entry moved")
ASSERT(__sem_signal_end <= 0xd7804, "signal veneer exceeds its stock extent")
ASSERT(xm1_rtos_semaphore_interrupt_signal == 0xd7804, "interrupt signal entry moved")
ASSERT(__sem_isignal_end <= 0xd7a14, "interrupt signal veneer exceeds its stock extent")
ASSERT(xm1_rtos_semaphore_wait == 0xd7a14, "wait entry moved")
ASSERT(__sem_wait_end <= 0xd7c54, "wait veneer exceeds its stock extent")
ASSERT(xm1_rtos_semaphore_poll == 0xd7c54, "poll entry moved")
ASSERT(__sem_poll_end <= 0xd7d90, "poll veneer exceeds its stock extent")
ASSERT(xm1_rtos_semaphore_timed_wait == 0xd7d90, "timed wait entry moved")
ASSERT(__sem_timed_wait_end <= 0xd8004, "timed wait veneer exceeds its stock extent")
ASSERT(xm1_rtos_semaphore_create == 0xdd26c, "create entry moved")
ASSERT(__sem_create_end <= 0xdd2fc, "create veneer exceeds its stock extent")
ASSERT(xm1_rtos_semaphore_delete == 0xdd2fc, "delete entry moved")
ASSERT(__sem_delete_end <= 0xdd360, "delete veneer exceeds its stock extent")
ASSERT(SIZEOF(.forbidden) == 0, "writable data present")
