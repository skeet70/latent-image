ENTRY(xm1_rtb4_note_abort_request)
MEMORY { INCLUDE fixed-memory.ld }
PHDRS {
  code PT_LOAD FLAGS(5);
  state PT_LOAD FLAGS(6);
}
__stock_nand_request_abort = 0x006f5480;
__stock_sdhc_clear_initialized_tail = 0x006fae60;
__sd_abort_seen_uncached = XM1_RTB4_SD_ABORT_SEEN + 0x40000000;
SECTIONS {
  .text 0x00acf800 : { KEEP(*(.text.rtb4_sd_lifecycle)) } > OWNED_FIXED :code
  .data 0x00acffc0 : {
    KEEP(*(.data.rtb4_sd_abort_seen))
    __sd_abort_seen_end = .;
    . = 0x00acffe0;
  } > OWNED_FIXED :state
  .unexpected : { *(.text*) *(.rodata*) *(.data*) *(.bss*) *(COMMON) } > OWNED_FIXED
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) }
}
ASSERT(SIZEOF(.text) > 0 && ADDR(.text) + SIZEOF(.text) <= ADDR(.data), "SD lifecycle observer exceeds its code reservation")
ASSERT(XM1_RTB4_SD_ABORT_SEEN == ADDR(.data) && __sd_abort_seen_end == ADDR(.data) + 4 &&
       ADDR(.data) + SIZEOF(.data) == 0x00acffe0, "SD lifecycle latch moved")
ASSERT(SIZEOF(.unexpected) == 0, "SD lifecycle observer has unplaced code or data")
