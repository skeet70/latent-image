/* The pulse unit's and the periodic timers' drivers over stock's bodies in `[0x64fbc4, 0x651400)`, `[0x652b90, 0x652ce0)`,
   `[0x654cc4, 0x655084)` and `[0x655b28, 0x656788)`: each entry at its stock address, what they share behind `start_interval`,
   the counter behind that. The owners are in stock's place, `[0x955a00, 0x955ac4)` and `[0x94446c, 0x9444cc)`, which the image
   loads as zeros. */
ENTRY(xm1_timer_channels_acquire_pulse)

xm1_timer_channels_enter_critical = 0x7235d8;
xm1_timer_channels_leave_critical = 0x7236b0;
xm1_timer_channels_allocate_handle = 0x65722c;
xm1_timer_channels_attach_interrupt = 0x64e918;
xm1_timer_channels_detach_interrupt = 0x64eb20;

MEMORY
{
  ACQUIRE_PULSE (rx) : ORIGIN = 0x64fbc4, LENGTH = 0x64fcc0 - 0x64fbc4
  RELEASE_PULSE (rx) : ORIGIN = 0x64fcc0, LENGTH = 0x64fd68 - 0x64fcc0
  START_INTERVAL (rx) : ORIGIN = 0x64fd68, LENGTH = 0x650000 - 0x64fd68
  START_TRAIN (rx) : ORIGIN = 0x650738, LENGTH = 0x650900 - 0x650738
  STOP_PULSE (rx) : ORIGIN = 0x652b90, LENGTH = 0x652ce0 - 0x652b90
  START_WAVE (rx) : ORIGIN = 0x654cc4, LENGTH = 0x655084 - 0x654cc4
  ACQUIRE_PERIODIC (rx) : ORIGIN = 0x655b28, LENGTH = 0x655c24 - 0x655b28
  RELEASE_PERIODIC (rx) : ORIGIN = 0x655c24, LENGTH = 0x655ccc - 0x655c24
  START_PERIODIC (rx) : ORIGIN = 0x655ccc, LENGTH = 0x655fe8 - 0x655ccc
  STOP_PERIODIC (rx) : ORIGIN = 0x655fe8, LENGTH = 0x656128 - 0x655fe8
  INTERRUPT_0 (rx) : ORIGIN = 0x656128, LENGTH = 0x656178 - 0x656128
  INTERRUPT_1 (rx) : ORIGIN = 0x656178, LENGTH = 0x6561c8 - 0x656178
  INTERRUPT_2 (rx) : ORIGIN = 0x6561c8, LENGTH = 0x656218 - 0x6561c8
  INTERRUPT_3 (rx) : ORIGIN = 0x656218, LENGTH = 0x656268 - 0x656218
  REST (rx) : ORIGIN = 0x650000, LENGTH = 0x650734 - 0x650000
  REFUSED (rwx) : ORIGIN = 0x650734, LENGTH = 4
  PULSE (rw) : ORIGIN = 0x955a00, LENGTH = 0x955ac4 - 0x955a00
  PERIODIC (rw) : ORIGIN = 0x94446c, LENGTH = 0x9444cc - 0x94446c
}

SECTIONS
{
  .panics : { *(.text.*panicking*) } > REST
  .acquire_pulse : { KEEP(*(.text.xm1_timer_channels_acquire_pulse)) } > ACQUIRE_PULSE
  .release_pulse : { KEEP(*(.text.xm1_timer_channels_release_pulse)) } > RELEASE_PULSE
  .start_interval : { KEEP(*(.text.xm1_timer_channels_start_interval)) } > START_INTERVAL
  .start_train : { KEEP(*(.text.xm1_timer_channels_start_train)) } > START_TRAIN
  .stop_pulse : { KEEP(*(.text.xm1_timer_channels_stop_pulse)) } > STOP_PULSE
  .start_wave : { KEEP(*(.text.xm1_timer_channels_start_wave)) } > START_WAVE
  .acquire_periodic : { KEEP(*(.text.xm1_timer_channels_acquire_periodic)) } > ACQUIRE_PERIODIC
  .release_periodic : { KEEP(*(.text.xm1_timer_channels_release_periodic)) } > RELEASE_PERIODIC
  .start_periodic : { KEEP(*(.text.xm1_timer_channels_start_periodic)) } > START_PERIODIC
  .stop_periodic : { KEEP(*(.text.xm1_timer_channels_stop_periodic)) } > STOP_PERIODIC
  .interrupt_0 : { KEEP(*(.text.xm1_timer_channels_interrupt_0)) } > INTERRUPT_0
  .interrupt_1 : { KEEP(*(.text.xm1_timer_channels_interrupt_1)) } > INTERRUPT_1
  .interrupt_2 : { KEEP(*(.text.xm1_timer_channels_interrupt_2)) } > INTERRUPT_2
  .interrupt_3 : { KEEP(*(.text.xm1_timer_channels_interrupt_3)) } > INTERRUPT_3
  .refused : { *(.data.refused) } > REFUSED
  .pulse (NOLOAD) : { *(.bss.pulse) } > PULSE
  .periodic (NOLOAD) : { *(.bss.periodic) } > PERIODIC
  .rest : { *(.text .text.* .rodata .rodata.*) } > REST
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > REFUSED
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(xm1_timer_channels_acquire_pulse == 0x64fbc4, "acquire_pulse moved")
ASSERT(xm1_timer_channels_release_pulse == 0x64fcc0, "release_pulse moved")
ASSERT(xm1_timer_channels_start_interval == 0x64fd68, "start_interval moved")
ASSERT(xm1_timer_channels_start_train == 0x650738, "start_train moved")
ASSERT(xm1_timer_channels_stop_pulse == 0x652b90, "stop_pulse moved")
ASSERT(xm1_timer_channels_start_wave == 0x654cc4, "start_wave moved")
ASSERT(xm1_timer_channels_acquire_periodic == 0x655b28, "acquire_periodic moved")
ASSERT(xm1_timer_channels_release_periodic == 0x655c24, "release_periodic moved")
ASSERT(xm1_timer_channels_start_periodic == 0x655ccc, "start_periodic moved")
ASSERT(xm1_timer_channels_stop_periodic == 0x655fe8, "stop_periodic moved")
ASSERT(xm1_timer_channels_interrupt_0 == 0x656128, "interrupt_0 moved")
ASSERT(xm1_timer_channels_interrupt_1 == 0x656178, "interrupt_1 moved")
ASSERT(xm1_timer_channels_interrupt_2 == 0x6561c8, "interrupt_2 moved")
ASSERT(xm1_timer_channels_interrupt_3 == 0x656218, "interrupt_3 moved")
ASSERT(SIZEOF(.panics) == 0, "a panic path")
ASSERT(SIZEOF(.forbidden) == 0, "other writable data")
