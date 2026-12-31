ENTRY(xm1_record_failure_entry)
SECTIONS
{
  . = 0x6000;
  .text : {
    KEEP(*(.text.entry))
    KEEP(*(.text.entry_started))
    *(.text*)
  }
  .rodata : { *(.rodata*) }
  .data : { *(.data*) }
  .bss : { *(.bss*) *(COMMON) }
  __record_failure_end = .;
  /DISCARD/ : {
    *(.ARM.exidx*)
    *(.ARM.extab*)
    *(.note*)
    *(.comment*)
  }
}
ASSERT(SIZEOF(.data) == 0 && SIZEOF(.bss) == 0, "the failure routine has writable statics")
/* The faults' stack grows down from 0x6fe0, their cells lie above it. */
ASSERT(__record_failure_end <= 0x6c00, "the failure routine reaches the faults' stack")

xm1_record_wait_done = 0x202c;
xm1_record_release_pads_and_power = 0x1de8;
