ENTRY(xm1_rtb4_dry_handoff)
MEMORY { INCLUDE fixed-memory.ld }
PHDRS {
  code PT_LOAD FLAGS(5);
  state PT_LOAD FLAGS(6);
}
__stock_read = 0x006f4910;
__stock_write = 0x006f45d4;
__stock_read_exit = 0x006f4b28;
__stock_write_exit = 0x006f490c;
__latch_abort = 0x00acf800;
__latch_clear = 0x00acf820;
__stock_attach_flagged = 0x00712228;
__stock_attach_unflagged = 0x0071222c;
__stock_mount = 0x00700c50;
__stock_dispatch_tail = 0x0071ff1c;
SECTIONS {
  .text 0x00acf844 : {
    KEEP(*(.text.rtb4_sd_dry_veneer))
    *(.text.xm1_rtb4_dry_*)
  } > OWNED_FIXED :code
  .data 0x00acffa0 : {
    KEEP(*(.data.rtb4_sd_dry))
    __sd_dry_state_end = .;
    . = 0x00acffc0;
  } > OWNED_FIXED :state
  .unexpected : { *(.text*) *(.rodata*) *(.data*) *(.bss*) *(COMMON) } > OWNED_FIXED
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) }
}
ASSERT(SIZEOF(.text) > 0 && ADDR(.text) + SIZEOF(.text) <= ADDR(.data), "SD dry probe exceeds its code reservation")
ASSERT(XM1_RTB4_SD_DRY == ADDR(.data) && __sd_dry_state_end == ADDR(.data) + 12 &&
       ADDR(.data) + SIZEOF(.data) == 0x00acffc0, "SD dry state moved")
ASSERT(SIZEOF(.unexpected) == 0, "SD dry probe has unplaced code or data")
