MEMORY { INCLUDE fixed-memory.ld }
ENTRY(xm1_root_task)
INCLUDE root-services.ld
PHDRS {
  code PT_LOAD FLAGS(5);
  data PT_LOAD FLAGS(6);
}
SECTIONS {
  .text : {
    __fixed_body_start = .;
    KEEP(*(.text.xm1_root_task))
    *(.text*) *(.rodata*)
    __rtb3_text_end = .;
  } > OWNED_FIXED :code
  .rtb3_challenge 0x00acffe0 : { KEEP(*(.rtb3.challenge)) } > OWNED_FIXED :data
  .rtb3_padding 0x00acfff0 : { LONG(0); LONG(0); LONG(0); LONG(0); } > OWNED_FIXED :data
  .data 0x00ad0000 : { KEEP(*(.data.rtb3)) *(.data*) __fixed_body_end = .; } > OWNED_FIXED :data
  .bss (NOLOAD) : { __fixed_bss_start = .; *(.bss*) *(COMMON) __fixed_bss_end = .; } > OWNED_FIXED :data
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.note*) *(.comment*) }
}
ASSERT(xm1_root_task == __fixed_body_start, "Root task entry moved")
ASSERT(__rtb3_text_end <= 0x00acffe0, "RTB3 code exceeds challenge boundary")
ASSERT(XM1_RTB3_CHALLENGE == 0x00acffe0 && SIZEOF(.rtb3_challenge) == 16, "RTB3 challenge moved")
ASSERT(ADDR(.rtb3_padding) == 0x00acfff0 && SIZEOF(.rtb3_padding) == 16, "RTB3 pad moved")
ASSERT(XM1_RTB3 == 0x00ad0000 && SIZEOF(.data) == 0x1880, "RTB3 file-backed receipt moved")
ASSERT(__fixed_body_end == 0x00ad1880 && __fixed_bss_start == __fixed_bss_end, "RTB3 body or BSS moved")
