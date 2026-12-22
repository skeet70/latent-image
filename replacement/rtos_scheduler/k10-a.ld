/* K10 loader A: the S2 bodies in place at their stock extents (scheduler-s2-a-placement.ld) and the route stubs in
   the bank above K9's run. */
ENTRY(xm1_rtos_scheduler_save)
INCLUDE scheduler-s2-a-placement.ld

MEMORY {
  bank (rx) : ORIGIN = 0xb27000, LENGTH = 0x1000
}

SECTIONS {
  .bank : {
    __k10_bank_start = .;
    KEEP(*(.text.k10_bank))
    *(.text .text.*)
    *(.rodata .rodata.*)
    __k10_bank_end = .;
  } > bank =0xf000f0e7
  .forbidden (NOLOAD) : { *(.data .data.* .bss .bss.* COMMON) } > bank
  .ARM.attributes 0 : { *(.ARM.attributes) }
  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx .ARM.exidx.* .ARM.extab .ARM.extab.* .comment .note .note.*) }
}

ASSERT(__s2_doorbell_body_end <= ORIGIN(s2_doorbell) + LENGTH(s2_doorbell), "S2 doorbell exceeds stock extent")
ASSERT(__s2_save_body_end <= ORIGIN(s2_save) + LENGTH(s2_save), "S2 save exceeds stock extent")
ASSERT(__s2_resume_body_end <= ORIGIN(s2_resume) + LENGTH(s2_resume), "S2 resume exceeds stock extent")
ASSERT(__s2_select_body_end <= ORIGIN(s2_select) + LENGTH(s2_select), "S2 select exceeds stock extent")
ASSERT(__s2_first_entry_body_end <= ORIGIN(s2_first_entry) + LENGTH(s2_first_entry), "S2 first_entry exceeds stock extent")
ASSERT(__s2_irq_return_body_end <= ORIGIN(s2_irq_return) + LENGTH(s2_irq_return), "S2 irq_return exceeds stock extent")
ASSERT(__s2_irq_resume_body_end <= ORIGIN(s2_irq_resume) + LENGTH(s2_irq_resume), "S2 irq_resume exceeds stock extent")
ASSERT(__s2_pool_body_end <= ORIGIN(s2_pool) + LENGTH(s2_pool), "S2 pool exceeds stock extent")
ASSERT(xm1_rtos_scheduler_doorbell == 0x40b00, "S2 doorbell moved")
ASSERT(xm1_rtos_scheduler_save == 0x43640, "S2 save moved")
ASSERT(xm1_rtos_scheduler_resume == 0x43668, "S2 resume moved")
ASSERT(xm1_rtos_scheduler_no_save == 0x43688, "S2 no-save moved")
ASSERT(xm1_rtos_scheduler_select == 0x436a4, "S2 select moved")
ASSERT(xm1_rtos_scheduler_null_select == 0x436e0, "S2 null branch moved")
ASSERT(xm1_rtos_scheduler_first_entry == 0x43728, "S2 first_entry moved")
ASSERT(xm1_rtos_scheduler_irq_return == 0x4375c, "S2 irq_return moved")
ASSERT(xm1_rtos_scheduler_irq_resume == 0x437a4, "S2 irq_resume moved")
ASSERT(xm1_rtos_scheduler_irq_tail == 0x437a8, "S2 irq_tail moved")
ASSERT(__k10_bank_end <= 0xb28000, "the K10 bank body leaves its run")
ASSERT(SIZEOF(.forbidden) == 0, "writable data present")
