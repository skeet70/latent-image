ENTRY(xm1_playback_source_entry)
EXTERN(xm1_playback_mode_entry xm1_playback_jpeg_acquire xm1_playback_jpeg_restart
       xm1_playback_jpeg_release xm1_playback_jpeg_interrupt xm1_playback_jpeg_build_request
       xm1_playback_jpeg_complete_first xm1_playback_jpeg_complete_second xm1_playback_jpeg_initialize
       xm1_playback_jpeg_reset_state xm1_playback_jpeg_restart_request xm1_playback_jpeg_cancel_timer
       xm1_playback_jpeg_preserve_prefix xm1_playback_jpeg_finish_request xm1_playback_jpeg_cancel_request
       xm1_playback_jpeg_submit xm1_playback_jpeg_develop_job4 xm1_playback_jpeg_record_notification
       xm1_playback_jpeg_clear_record_release)
MEMORY {
  INCLUDE fixed-memory.ld
}
PHDRS {
  code PT_LOAD FLAGS(5);
  ro PT_LOAD FLAGS(4);
  trace PT_LOAD FLAGS(6);
}
SECTIONS {
  .text 0xad3300 : {
    __cold_playback_start = .;
    *(.text .text.*)
  } > OWNED_FIXED :code
  .rodata ALIGN(4) : {
    *(.rodata .rodata.* .data.rel.ro .data.rel.ro.*)
    . = ALIGN(4);
  } > OWNED_FIXED :ro
  /* The decoder's reset record and the word of the lost devices, zero in the image. */
  .data : {
    *(.data .data.*)
    . = ALIGN(4);
    __cold_playback_end = .;
  } > OWNED_FIXED
  .bss.playback_trace 0xad9000 (NOLOAD) : {
    *(.bss.XM1_TRACE)
    *(.bss.XM1_JPEG_PENDING)
  } > OWNED_FIXED :trace
  .bss.playback_receipt 0xadff80 (NOLOAD) : {
    KEEP(*(.bss.XM1_COLD_PLAY_RECEIPT))
  } > OWNED_FIXED :trace
  .bss (NOLOAD) : { *(.bss .bss.*) *(COMMON) } > OWNED_FIXED
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) }
}
ASSERT(SIZEOF(.data) == 16 && SIZEOF(.bss) == 0, "cold JPEG component contains writable link state")
ASSERT(SIZEOF(.bss.playback_trace) == 0 || SIZEOF(.bss.playback_trace) == 0x6f20, "cold JPEG trace storage size changed")
ASSERT(SIZEOF(.bss.playback_trace) == 0 || __cold_playback_end <= ADDR(.bss.playback_trace), "cold JPEG code overlaps trace storage")
ASSERT(SIZEOF(.bss.playback_receipt) == 0 || (SIZEOF(.bss.playback_trace) == 0x6f20 && SIZEOF(.bss.playback_receipt) == 128), "cold JPEG receipt layout changed")
ASSERT(__cold_playback_end <= ORIGIN(OWNED_FIXED) + LENGTH(OWNED_FIXED), "cold JPEG component leaves the bank")
