/* The time services in the stock extents they replace, `[0x64e918, 0x64ebd0)` and `[0x69b1a0, 0x69c77c)`, with their
   state in the RAM of stock's timer slots and delay control. Link with `--enable-non-contiguous-regions`. */
ENTRY(xm1_time_initialize)

xm1_kernel_console9 = 0x41a34;
xm1_kernel_critical_enter = 0x7235d8;
xm1_kernel_critical_exit = 0x7236b0;
memcpy = 0x89d908;
__aeabi_memcpy = 0x89d908;
__aeabi_memcpy4 = 0x89d908;
__aeabi_uidiv = 0x4d978;

MEMORY
{
  E1 (rx) : ORIGIN = 0x64e918, LENGTH = 4
  R1 (rx) : ORIGIN = 0x64e91c, LENGTH = 0x64eb20 - 0x64e91c
  E2 (rx) : ORIGIN = 0x64eb20, LENGTH = 4
  R2 (rx) : ORIGIN = 0x64eb24, LENGTH = 0x64ebd0 - 0x64eb24
  E3 (rx) : ORIGIN = 0x69b1a0, LENGTH = 4
  R3 (rx) : ORIGIN = 0x69b1a4, LENGTH = 0x69b228 - 0x69b1a4
  E4 (rx) : ORIGIN = 0x69b228, LENGTH = 4
  R4 (rx) : ORIGIN = 0x69b22c, LENGTH = 0x69b328 - 0x69b22c
  E5 (rx) : ORIGIN = 0x69b328, LENGTH = 4
  R5 (rx) : ORIGIN = 0x69b32c, LENGTH = 0x69b7a4 - 0x69b32c
  E6 (rx) : ORIGIN = 0x69b7a4, LENGTH = 4
  R6 (rx) : ORIGIN = 0x69b7a8, LENGTH = 0x69b9c4 - 0x69b7a8
  E7 (rx) : ORIGIN = 0x69b9c4, LENGTH = 4
  R7 (rx) : ORIGIN = 0x69b9c8, LENGTH = 0x69bdc0 - 0x69b9c8
  E8 (rx) : ORIGIN = 0x69bdc0, LENGTH = 4
  R8 (rx) : ORIGIN = 0x69bdc4, LENGTH = 0x69c364 - 0x69bdc4
  E9 (rx) : ORIGIN = 0x69c364, LENGTH = 4
  R9 (rx) : ORIGIN = 0x69c368, LENGTH = 0x69c3f8 - 0x69c368
  E10 (rx) : ORIGIN = 0x69c3f8, LENGTH = 4
  R10 (rx) : ORIGIN = 0x69c3fc, LENGTH = 0x69c430 - 0x69c3fc
  E11 (rx) : ORIGIN = 0x69c430, LENGTH = 4
  R11 (rx) : ORIGIN = 0x69c434, LENGTH = 0x69c4a4 - 0x69c434
  E12 (rx) : ORIGIN = 0x69c4a4, LENGTH = 4
  R12 (rx) : ORIGIN = 0x69c4a8, LENGTH = 0x69c628 - 0x69c4a8
  E13 (rx) : ORIGIN = 0x69c628, LENGTH = 4
  R13 (rx) : ORIGIN = 0x69c62c, LENGTH = 0x69c77c - 0x69c62c
  DELAY (rw) : ORIGIN = 0x954de4, LENGTH = 0x9552d4 - 0x954de4
  TIMER (rw) : ORIGIN = 0x95ab1c, LENGTH = 0x95ada0 - 0x95ab1c
}

SECTIONS
{
  .e1 : { KEEP(*(.entry.64e918)) } > E1
  .e2 : { KEEP(*(.entry.64eb20)) } > E2
  .e3 : { KEEP(*(.entry.69b1a0)) } > E3
  .e4 : { KEEP(*(.entry.69b228)) } > E4
  .e5 : { KEEP(*(.entry.69b328)) } > E5
  .e6 : { KEEP(*(.entry.69b7a4)) } > E6
  .e7 : { KEEP(*(.entry.69b9c4)) } > E7
  .e8 : { KEEP(*(.entry.69bdc0)) } > E8
  .e9 : { KEEP(*(.entry.69c364)) } > E9
  .e10 : { KEEP(*(.entry.69c3f8)) } > E10
  .e11 : { KEEP(*(.entry.69c430)) } > E11
  .e12 : { KEEP(*(.entry.69c4a4)) } > E12
  .e13 : { KEEP(*(.entry.69c628)) } > E13
  .r1 : { *(.text.*5stock5serve*) *(.text.*10slot_table5block*) } > R1
  .r2 : { *(.text.xm1_time_disarm_delay) *(.text.*12current_task) } > R2
  .r3 : { *(.text.xm1_time_arm_delay) } > R3
  .r4 : { *(.text.xm1_time_tick) } > R4
  .r5 : { *(.text.xm1_time_delay) *(.text.*6Timers5start*) *(.text.xm1_time_shutdown) } > R5
  .r6 : { *(.text.xm1_time_delay_tick) *(.text.xm1_time_initialize) } > R6
  .r7 : { *(.text.*12message_post) *(.text.xm1_time_attach) *(.text.xm1_time_cancel) *(.text.xm1_time_create_delay) } > R7
  .r9 : { *(.text.*5stock6delete) } > R9
  .r10 : { *(.text.xm1_kernel_enter_slot) } > R10
  .r11 : { *(.text.xm1_time_delete_timer) } > R11
  .r12 : { *(.text.*5stock6notify) *(.text.*6Status5check) } > R12
  .r13 : { *(.text.xm1_time_start) *(.text.xm1_time_delay_task) } > R13
  .r8 : { *(.text .text.* .rodata .rodata.*) } > R8
  .delay (NOLOAD) : { *(.bss.*DELAY*) *(.bss.*TELEMETRY*) } > DELAY
  .timer (NOLOAD) : { *(.bss.*TIMERS*) } > TIMER
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > R8
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(SIZEOF(.forbidden) == 0, "initialized or unplaced writable data")
