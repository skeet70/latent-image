MEMORY { INCLUDE fixed-memory.ld }
ENTRY(xm1_root_task)
INCLUDE root-services.ld
PHDRS {
  code PT_LOAD FLAGS(5);
  data PT_LOAD FLAGS(6);
}
SECTIONS {
  .text : { __fixed_body_start = .; KEEP(*(.text.xm1_root_task)) *(.text*) *(.rodata*) } > OWNED_FIXED :code
  .data ALIGN(32) : { KEEP(*(.data.root_milestones)) __fixed_body_end = .; } > OWNED_FIXED :data
  .bss (NOLOAD) : { __fixed_bss_start = .; *(.bss*) *(COMMON) __fixed_bss_end = .; } > OWNED_FIXED :data
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.note*) *(.comment*) }
}
ASSERT(xm1_root_task == __fixed_body_start, "Root task entry moved")
ASSERT(XM1_ROOT_MILESTONES == ADDR(.data) && SIZEOF(.data) == 64 && SIZEOF(.bss) == 0, "Root milestones must be file-backed")
