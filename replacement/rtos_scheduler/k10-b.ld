/* K10 loader B, for the native oracles: the S2 bodies in place at their stock extents (scheduler-s2-b-placement.ld) and
   the route stubs at a harness address (`xm1_trace_wire::domain_b_harness`). */
ENTRY(xm1_rtos_scheduler_save)
INCLUDE scheduler-s2-b-placement.ld

MEMORY {
  harness (rx) : ORIGIN = 0xbf1000, LENGTH = 0xa00
}

SECTIONS {
  .harness : {
    __k10_harness_start = .;
    KEEP(*(.text.k10_bank))
    *(.text .text.*)
    *(.rodata .rodata.*)
    __k10_harness_end = .;
  } > harness =0xf000f0e7
  .forbidden (NOLOAD) : { *(.data .data.* .bss .bss.* COMMON) } > harness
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
ASSERT(xm1_rtos_scheduler_doorbell == 0xd0b00, "S2 doorbell moved")
ASSERT(xm1_rtos_scheduler_save == 0xd3640, "S2 save moved")
ASSERT(xm1_rtos_scheduler_resume == 0xd3668, "S2 resume moved")
ASSERT(xm1_rtos_scheduler_no_save == 0xd3688, "S2 no-save moved")
ASSERT(xm1_rtos_scheduler_select == 0xd36a4, "S2 select moved")
ASSERT(xm1_rtos_scheduler_null_select == 0xd36e0, "S2 null branch moved")
ASSERT(xm1_rtos_scheduler_first_entry == 0xd3728, "S2 first_entry moved")
ASSERT(xm1_rtos_scheduler_irq_return == 0xd375c, "S2 irq_return moved")
ASSERT(xm1_rtos_scheduler_irq_resume == 0xd37a4, "S2 irq_resume moved")
ASSERT(xm1_rtos_scheduler_irq_tail == 0xd37a8, "S2 irq_tail moved")
ASSERT(SIZEOF(.forbidden) == 0, "writable data present")
