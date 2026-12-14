ENTRY(xm1_startup_dispatch_entry)
MEMORY { INCLUDE fixed-memory.ld }
xm1_startup_mode = 0x657184;
xm1_startup_clear = 0x7221a0;
xm1_startup_install = 0x725a04;
xm1_startup_submit = 0x725dd8;
PHDRS
{
  code PT_LOAD FLAGS(5);
  identity PT_LOAD FLAGS(4);
  lanes PT_LOAD FLAGS(6);
}
SECTIONS
{
  .text : {
    __fixed_body_start = .;
    KEEP(*(.text.entry))
    *(.text*)
    __startup_sd_code_end = .;
  } > OWNED_FIXED :code
  .rodata : { *(.rodata*) } > OWNED_FIXED :code
  .startup_sd.identity ALIGN(32) : { KEEP(*(.startup_sd.identity)) } > OWNED_FIXED :identity
  .startup_sd.lane_a ALIGN(32) : { KEEP(*(.startup_sd.lane_a)) } > OWNED_FIXED :lanes
  .startup_sd.lane_b ALIGN(32) : {
    KEEP(*(.startup_sd.lane_b))
    __fixed_body_end = .;
  } > OWNED_FIXED :lanes
  .data : { *(.data*) } > OWNED_FIXED :lanes
  .bss (NOLOAD) : {
    __fixed_bss_start = .;
    *(.bss*) *(COMMON)
    __fixed_bss_end = .;
  } > OWNED_FIXED :lanes
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.note*) *(.comment*) }
}
ASSERT(SIZEOF(.data) == 0 && SIZEOF(.bss) == 0, "SD dispatcher requires only file-backed lanes")
ASSERT(__fixed_bss_start == __fixed_body_end, "unexpected SD dispatcher section after lanes")
ASSERT(SIZEOF(.startup_sd.identity) == 32, "SD dispatcher identity size differs")
ASSERT(SIZEOF(.startup_sd.lane_a) == 608 && SIZEOF(.startup_sd.lane_b) == 288, "SD dispatcher lane sizes differ")
