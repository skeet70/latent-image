/* Root alone above the kernel units, `[0xb36000, 0xbf1a00)` (issue #186). `__root_enforce` nonzero refuses an image past
   the limit; zero links it for measurement. */
ENTRY(xm1_saclac_dispatch_entry)
EXTERN(XM1_KERNEL_BOUNDARY XM1_SACLAC_TASK_STACK XM1_SACLAC_CONSTRUCTOR_STACK xm1_root_create_task_bridge)
EXTERN(xm1_saclac_dispatch_entry xm1_saclac_router_entry xm1_saclac_driver_entry)
PROVIDE(__saclac_runtime_stack_words = 0x40a5b354);
/* No heap unit in this link; the C1 trace configuration only copies the address. */
PROVIDE(rb_heap_halt_record = 0);
MEMORY {
  ROOT (rwx) : ORIGIN = 0x00b36000, LENGTH = 0x00200000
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
    KEEP(*(.rodata.XM1_REQUIRES_LENS_SAFETY_CONTRACT)) KEEP(*(.rodata.XM1_LENS_ABSENT_ONLY))
    *(.rodata .rodata.* .data.rel.ro .data.rel.ro.*)
  } > ROOT
  .data : ALIGN(8) { *(.data .data.*) *(.got*) } > ROOT
  .bss (NOLOAD) : ALIGN(8) { *(.bss .bss.*) *(COMMON) . = ALIGN(4); __root_end = .; } > ROOT
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.eh_frame*) *(.debug*) *(.llvm_addrsig) }
}
__power_cpu_start = __root_start;
__power_cpu_end = __root_end;
ASSERT(__root_enforce == 0 || __root_end <= 0x00bf1a00, "Root exceeds [0xb36000, 0xbf1a00)")
