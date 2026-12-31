/* The television's driver over stock's bodies in `[0x6d4834, 0x6d6e70)` and the forwarders `[0x6ce82c, 0x6ce8f0)` that alone
   call them, and its state in stock's `[0x93a760, 0x93a80c)`. */
ENTRY(xm1_television_task)

xm1_television_queue_create = 0x724cdc;
xm1_television_task_create = 0x725dd8;
xm1_television_post = 0x72503c;
xm1_television_receive = 0x725318;
xm1_television_notify = 0x72b680;
xm1_television_attach = 0x64e918;
xm1_television_detach = 0x64eb20;
xm1_television_timer_start = 0x69b328;
xm1_television_timer_cancel = 0x69b7a4;
xm1_television_open_gate = 0x649c4c;
xm1_television_configuration = 0x69f8fc;
xm1_television_hold = 0x723ffc;
xm1_television_sleep = 0x69b9c4;
xm1_television_sleep_ticks = 0x723ce8;

MEMORY
{
  FORWARD (rx) : ORIGIN = 0x6ce82c, LENGTH = 0x6ce8f0 - 0x6ce82c
  DRIVER (rx) : ORIGIN = 0x6d4834, LENGTH = 0x6d6e70 - 0x6d4834
  STATE (rw) : ORIGIN = 0x93a760, LENGTH = 0x93a80c - 0x93a760
}

SECTIONS
{
  .forward : { KEEP(*(.text.forward)) } > FORWARD
  .driver : { KEEP(*(.text.xm1_television_*)) *(.text .text.* .rodata .rodata.*) } > DRIVER
  .state (NOLOAD) : { *(.bss.*STATE*) } > STATE
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > DRIVER
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(xm1_television_forward_create == 0x6ce82c, "create moved")
ASSERT(xm1_television_forward_show == 0x6ce84c, "show moved")
ASSERT(xm1_television_forward_hide == 0x6ce860, "hide moved")
ASSERT(xm1_television_forward_source == 0x6ce870, "source moved")
ASSERT(xm1_television_forward_mute == 0x6ce8a0, "the sound's mute moved")
ASSERT(xm1_television_forward_unmute == 0x6ce8b0, "the sound's unmute moved")
ASSERT(SIZEOF(.forbidden) == 0, "initialized or unplaced writable data")
