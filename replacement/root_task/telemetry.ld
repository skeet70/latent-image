MEMORY { INCLUDE fixed-memory.ld }
ENTRY(xm1_root_telemetry)
INCLUDE root-services.ld
__fixed_header_build_id = ORIGIN(OWNED_FIXED) - 16;
PHDRS {
  code PT_LOAD FLAGS(5);
  data PT_LOAD FLAGS(6);
}
SECTIONS {
  .text : {
    __fixed_body_start = .;
    KEEP(*(.text.xm1_root_telemetry))
    *(.text*)
  } > OWNED_FIXED :code
  .rodata : { *(.rodata*) } > OWNED_FIXED :code
  .data : { *(.data*) } > OWNED_FIXED :data
  __fixed_body_end = .;
  .bss ALIGN(32) (NOLOAD) : {
    __fixed_bss_start = .;
    *(.bss*) *(COMMON)
    __fixed_bss_end = .;
  } > OWNED_FIXED :data
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.note*) *(.comment*) }
}
ASSERT(xm1_root_telemetry == __fixed_body_start, "Root telemetry entry moved")
ASSERT(SIZEOF(.data) == 0, "Root telemetry has initialized mutable state")
ASSERT(XM1_TRACE == __fixed_bss_start && SIZEOF(.bss) == 0x6f00, "Root telemetry has unexpected BSS")
