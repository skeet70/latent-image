/* KD4c's called wait (vector-wait.S): its code between the bounded waits' bank (witness-spin.ld) and the safety stage at
   0xb28600, and the four words of that bank it changes. */
ENTRY(xm1_spin_vector_wait)

/* In the bounded waits' bank, the same in every image with them. */
xm1_spin_global_loop = 0xb28020;
xm1_spin_after_frame_word = 0xb28280;
xm1_spin_head_vector_claim = 0x402a0;

SECTIONS
{
  .blink_site 0xb2809c : { KEEP(*(.text.vector_wait_blink_site)) }
  .row_site 0xb280b4 : { KEEP(*(.text.vector_wait_row_site)) }
  .last_head 0xb280f0 : { KEEP(*(.text.vector_wait_last_head)) }
  .frame 0xb2827c : { KEEP(*(.text.vector_wait_frame)) }
  .wait 0xb285b8 : { KEEP(*(.text.vector_wait)) }
  .forbidden (NOLOAD) : { *(.text .text.* .rodata .rodata.* .data .data.* .bss .bss.* COMMON) }

  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.comment) *(.debug*) *(.note*) }
}

ASSERT(xm1_spin_vector_wait == 0xb285b8, "the called vector wait moved")
ASSERT(SIZEOF(.blink_site) == 4 && SIZEOF(.row_site) == 4 && SIZEOF(.last_head) == 4 && SIZEOF(.frame) == 4, "a changed word is not one word")
ASSERT(ADDR(.wait) + SIZEOF(.wait) <= 0xb28600, "the wait reaches the safety stage")
ASSERT(SIZEOF(.forbidden) == 0, "unplaced code or data")
