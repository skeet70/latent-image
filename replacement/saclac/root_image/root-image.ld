/* Root alone at the top of its range `[0xb36000, 0xbf1a00)` (issue #186). Task 43's 32 KiB stack takes the range's start,
   so an overflow runs down into the filler below 0xb36000. The last 88 bytes hold the answer about the next shot, a refused shot's word, the hold's
   count, the position inputs, the image's CRC
   and the USB record. `__root_enforce`
   nonzero refuses an image past the limit; zero links it for measurement. */
ENTRY(xm1_saclac_dispatch_entry)
EXTERN(XM1_KERNEL_BOUNDARY XM1_SACLAC_TASK_STACK XM1_SACLAC_CONSTRUCTOR_STACK xm1_root_create_task_bridge)
EXTERN(xm1_saclac_dispatch_entry xm1_saclac_router_entry xm1_saclac_driver_entry)
EXTERN(xm1_root_start_soak xm1_root_count_return xm1_root_count_resume XM1_ROOT_NEEDS_SWITCH_OFF)
XM1_ROOT_RECORD = 0x00bf19c0;
XM1_ROOT_IMAGE_CRC = XM1_ROOT_RECORD - 4;
XM1_ROOT_POSITION_INPUTS = XM1_ROOT_IMAGE_CRC - 8;
XM1_ROOT_LIVE_VIEW_HOLDS = XM1_ROOT_POSITION_INPUTS - 4;
XM1_ROOT_SHOT_REFUSAL = XM1_ROOT_LIVE_VIEW_HOLDS - 4;
XM1_ROOT_NEXT_SHOT = XM1_ROOT_SHOT_REFUSAL - 4;
/* Words 11 to 13, then 14 and 15. */
XM1_ROOT_PANIC = XM1_ROOT_RECORD + 0x2c;
XM1_ROOT_DROPS = XM1_ROOT_RECORD + 0x38;
/* ARM entries the assembly branches to: an absolute symbol of the same object would lose its relocation. */
xm1_stock_sleep = 0x00728c60;
xm1_stock_create_task = 0x00725dd8;
xm1_stock_after_task43 = 0x00fea408;
xm1_stock_exit_return = 0x00040364;
xm1_stock_resume_return = 0x000437a8;
PROVIDE(__saclac_runtime_stack_words = 0x40a5b354);
/* No heap unit in this link; the C1 trace configuration only copies the address. */
PROVIDE(rb_heap_halt_record = 0);
MEMORY {
  ROOT (rwx) : ORIGIN = 0x00b3e000, LENGTH = 0x00200000
  DISPATCH (rx) : ORIGIN = 0x00efca6c, LENGTH = 4
  ROUTER (rx) : ORIGIN = 0x00efcb88, LENGTH = 4
  DRIVER (rx) : ORIGIN = 0x00f01bc8, LENGTH = 4
}
SECTIONS {
  .dispatch : { KEEP(*(.text.xm1_saclac_dispatch_entry)) } > DISPATCH
  .router : { KEEP(*(.text.xm1_saclac_router_entry)) } > ROUTER
  .driver : { KEEP(*(.text.xm1_saclac_driver_entry)) } > DRIVER
  .text : {
    __root_start = .;
    __core_text_start = .;
    INCLUDE core-text.ld
    __core_text_end = .;
    *(.text .text.*)
  } > ROOT
  .rodata : ALIGN(4) {
    KEEP(*(.rodata.XM1_KERNEL_BOUNDARY)) KEEP(*(.rodata.XM1_SACLAC_TASK_STACK)) KEEP(*(.rodata.XM1_SACLAC_CONSTRUCTOR_STACK))
    KEEP(*(.rodata.XM1_REQUIRES_LENS_SAFETY_CONTRACT)) KEEP(*(.rodata.XM1_LENS_ABSENT_ONLY)) KEEP(*(.rodata.XM1_LENS_BY_LAYER)) KEEP(*(.rodata.XM1_ROOT_NEEDS_SWITCH_OFF))
    *(.rodata .rodata.* .data.rel.ro .data.rel.ro.*)
    . = ALIGN(4);
    __root_constants_end = .;
  } > ROOT
  .data : ALIGN(8) { *(.data .data.*) *(.got*) } > ROOT
  .bss (NOLOAD) : ALIGN(8) { *(.bss .bss.*) *(COMMON) . = ALIGN(4); __root_end = .; } > ROOT
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.eh_frame*) *(.debug*) *(.llvm_addrsig) }
}
__power_cpu_start = __root_start;
__power_cpu_end = __root_end;
ASSERT(__root_start == 0x00b36000 + 0x8000, "Task 43's stack does not end at the image")
ASSERT(XM1_ROOT_NEXT_SHOT == 0x00bf19a8, "`xm1_trace_wire::next_shot` has another address")
ASSERT(__root_enforce == 0 || __root_end <= XM1_ROOT_NEXT_SHOT, "Root exceeds its range")
