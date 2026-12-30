MEMORY { INCLUDE fixed-memory.ld }
ENTRY(xm1_record_root_registration)
PROVIDE(xm1_app_register_callback = 0x725424);
PHDRS {
  code PT_LOAD FLAGS(5);
  data PT_LOAD FLAGS(6);
}
SECTIONS {
  .text : { __fixed_body_start = .; KEEP(*(.text.entry)) *(.text*) *(.rodata*) } > OWNED_FIXED :code
  .data ALIGN(32) : { KEEP(*(.data.registration)) __fixed_body_end = .; } > OWNED_FIXED :data
  .bss (NOLOAD) : { __fixed_bss_start = .; *(.bss*) *(COMMON) __fixed_bss_end = .; } > OWNED_FIXED :data
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.note*) *(.comment*) }
}
ASSERT(xm1_record_root_registration == __fixed_body_start, "Root registration probe entry moved")
ASSERT(XM1_ROOT_REGISTRATION == ADDR(.data) && SIZEOF(.data) == 32 && SIZEOF(.bss) == 0, "registration receipt must be file-backed")
