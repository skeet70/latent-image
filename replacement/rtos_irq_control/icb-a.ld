ENTRY(xm1_rtos_irq_enter_a)

/* Loader A's interrupt-control, F-mask and cache entries in their stock extents. The bodies that do not fit are in a run
   of K7b's fill and one of K2's. */
MEMORY {
  slots (rx) : ORIGIN = 0x41108, LENGTH = 0x38
  mask_irq_fiq (rx) : ORIGIN = 0x42560, LENGTH = 0x14
  mask_fiq (rx) : ORIGIN = 0x42588, LENGTH = 0x14
  cache (rx) : ORIGIN = 0x425c8, LENGTH = 0x1f0
  reset (rx) : ORIGIN = 0x42a98, LENGTH = 0x68
  controller (rx) : ORIGIN = 0x42eb0, LENGTH = 0x640
  define (rx) : ORIGIN = 0x4d8fc, LENGTH = 0x7c
  fill_enable (rx) : ORIGIN = 0x454f4, LENGTH = 0x338
  fill_rest (rx) : ORIGIN = 0x4971c, LENGTH = 0x3d0
}

SECTIONS {
  .irq_slots : {
    KEEP(*(.text.irq_body_enable))
    . = 0x41124;
    KEEP(*(.text.irq_body_disable))
    . = 0x41140;
  } > slots =0xf000f0e7
  .irq_mask_irq_fiq : {
    KEEP(*(.text.irq_veneer_mask_save_irq_fiq))
    . = 0x42568;
    KEEP(*(.text.irq_veneer_mask_restore_irq_fiq))
    . = 0x42574;
  } > mask_irq_fiq =0xf000f0e7
  .irq_mask_fiq : {
    KEEP(*(.text.irq_veneer_mask_save_fiq))
    . = 0x42590;
    KEEP(*(.text.irq_veneer_mask_restore_fiq))
    . = 0x4259c;
  } > mask_fiq =0xf000f0e7
  .irq_cache : {
    KEEP(*(.text.irq_veneer_cache_enable_instruction))
    . = 0x425d0;
    KEEP(*(.text.irq_veneer_cache_enable_data))
    . = 0x425d8;
    KEEP(*(.text.irq_veneer_cache_disable_instruction))
    . = 0x425e0;
    KEEP(*(.text.irq_veneer_cache_disable_data))
    KEEP(*(.text.irq_body_cache_disable_instruction))
    KEEP(*(.text.irq_body_cache_disable_data))
    . = 0x4262c;
    KEEP(*(.text.irq_veneer_cache_invalidate_instruction_range))
    . = 0x42634;
    KEEP(*(.text.irq_veneer_cache_clean_invalidate_data_range))
    . = 0x4263c;
    KEEP(*(.text.irq_veneer_cache_clean_data_range))
    . = 0x42644;
    KEEP(*(.text.irq_veneer_cache_invalidate_data_range))
    KEEP(*(.text.irq_body_cache_clean_invalidate_data_range))
    KEEP(*(.text.irq_body_cache_clean_data_range))
    . = 0x427b8;
  } > cache =0xf000f0e7
  .irq_reset : {
    KEEP(*(.text.irq_veneer_irq_reset))
    . = 0x42adc;
    KEEP(*(.text.irq_body_handler))
    . = 0x42b00;
  } > reset =0xf000f0e7
  .irq_controller : {
    KEEP(*(.text.irq_body_controller_disable))
    . = 0x430a8;
    KEEP(*(.text.irq_body_enter))
    . = 0x431d8;
    KEEP(*(.text.irq_body_leave))
    . = 0x432f8;
    KEEP(*(.text.irq_body_set_enable))
    . = 0x43358;
    KEEP(*(.text.irq_body_clear))
    . = 0x433e4;
    KEEP(*(.text.irq_veneer_irq_raise))
    . = 0x43444;
    KEEP(*(.text.irq_veneer_irq_clear_pending))
    . = 0x434a4;
    KEEP(*(.text.irq_body_copy_active))
    . = 0x434f0;
  } > controller =0xf000f0e7
  .irq_define : {
    KEEP(*(.text.irq_veneer_irq_define))
    . = 0x4d978;
  } > define =0xf000f0e7
  .irq_fill_enable : {
    KEEP(*(.text.irq_body_controller_enable))
    KEEP(*(.text.irq_body_configure))
    KEEP(*(.text.irq_body_cache_enable_instruction))
    KEEP(*(.text.irq_body_cache_enable_data))
    KEEP(*(.text.irq_body_cache_invalidate_instruction_range))
    KEEP(*(.text.irq_body_cache_invalidate_data_range))
  } > fill_enable
  .irq_fill_rest : {
    KEEP(*(.text.irq_body_define))
    KEEP(*(.text.irq_body_raise))
    KEEP(*(.text.irq_body_clear_pending))
    KEEP(*(.text.irq_body_reset))
    KEEP(*(.text.irq_body_mask_save_irq_fiq))
    KEEP(*(.text.irq_body_mask_restore_irq_fiq))
    KEEP(*(.text.irq_body_mask_save_fiq))
    KEEP(*(.text.irq_body_mask_restore_fiq))
  } > fill_rest
  /DISCARD/ : { *(.text.irq_body_mask_save_irq .text.irq_body_mask_restore_irq .text.irq_body_identity .text.irq_body_core_index .text.irq_body_initialize) }
  .forbidden (NOLOAD) : { *(.text .text.* .rodata .rodata.* .data .data.* .bss .bss.* COMMON) } > fill_rest
  .ARM.attributes 0 : { *(.ARM.attributes) }
  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx .ARM.exidx.* .ARM.extab .ARM.extab.* .comment .note .note.*) }
}

xm1_rtos_irq_slot_enable = xm1_rtos_irq_slot_enable_a;
ASSERT(xm1_rtos_irq_slot_enable == 0x41108, "irq_slot_enable is not at its stock entry")
xm1_rtos_irq_slot_disable = xm1_rtos_irq_slot_disable_a;
ASSERT(xm1_rtos_irq_slot_disable == 0x41124, "irq_slot_disable is not at its stock entry")
xm1_rtos_irq_handler = xm1_rtos_irq_handler_a;
ASSERT(xm1_rtos_irq_handler == 0x42adc, "irq_handler is not at its stock entry")
xm1_rtos_irq_disable = xm1_rtos_irq_disable_a;
ASSERT(xm1_rtos_irq_disable == 0x42eb0, "irq_disable is not at its stock entry")
xm1_rtos_irq_enter = xm1_rtos_irq_enter_a;
ASSERT(xm1_rtos_irq_enter == 0x430a8, "irq_enter is not at its stock entry")
xm1_rtos_irq_leave = xm1_rtos_irq_leave_a;
ASSERT(xm1_rtos_irq_leave == 0x431d8, "irq_leave is not at its stock entry")
xm1_rtos_irq_set_enable = xm1_rtos_irq_set_enable_a;
ASSERT(xm1_rtos_irq_set_enable == 0x432f8, "irq_set_enable is not at its stock entry")
xm1_rtos_irq_clear = xm1_rtos_irq_clear_a;
ASSERT(xm1_rtos_irq_clear == 0x43358, "irq_clear is not at its stock entry")
xm1_rtos_irq_copy_active = xm1_rtos_irq_copy_active_a;
ASSERT(xm1_rtos_irq_copy_active == 0x434a4, "irq_copy_active is not at its stock entry")
ASSERT(xm1_rtos_irq_define == 0x4d8fc, "irq_define is not at its stock entry")
ASSERT(xm1_rtos_mask_save_irq_fiq == 0x42560, "mask_save_irq_fiq is not at its stock entry")
ASSERT(xm1_rtos_mask_restore_irq_fiq == 0x42568, "mask_restore_irq_fiq is not at its stock entry")
ASSERT(xm1_rtos_mask_save_fiq == 0x42588, "mask_save_fiq is not at its stock entry")
ASSERT(xm1_rtos_mask_restore_fiq == 0x42590, "mask_restore_fiq is not at its stock entry")
ASSERT(xm1_rtos_cache_enable_instruction == 0x425c8, "cache_enable_instruction is not at its stock entry")
ASSERT(xm1_rtos_cache_enable_data == 0x425d0, "cache_enable_data is not at its stock entry")
ASSERT(xm1_rtos_cache_disable_instruction == 0x425d8, "cache_disable_instruction is not at its stock entry")
ASSERT(xm1_rtos_cache_disable_data == 0x425e0, "cache_disable_data is not at its stock entry")
ASSERT(xm1_rtos_cache_invalidate_instruction_range == 0x4262c, "cache_invalidate_instruction_range is not at its stock entry")
ASSERT(xm1_rtos_cache_clean_invalidate_data_range == 0x42634, "cache_clean_invalidate_data_range is not at its stock entry")
ASSERT(xm1_rtos_cache_clean_data_range == 0x4263c, "cache_clean_data_range is not at its stock entry")
ASSERT(xm1_rtos_cache_invalidate_data_range == 0x42644, "cache_invalidate_data_range is not at its stock entry")
ASSERT(xm1_rtos_irq_reset == 0x42a98, "irq_reset is not at its stock entry")
ASSERT(xm1_rtos_irq_raise == 0x433e4, "irq_raise is not at its stock entry")
ASSERT(xm1_rtos_irq_clear_pending == 0x43444, "irq_clear_pending is not at its stock entry")
ASSERT(SIZEOF(.forbidden) == 0, "unplaced code or writable data")
