/* The lamps over stock's bodies in `[0x6a4660, 0x6a5634)` and the front light's `[0x69c77c, 0x69c9f8)`, each entry at its stock
   address and other bodies where they fit, and their state in stock's `[0x916560, 0x9165b0)`. */
ENTRY(xm1_lamps_start)

xm1_lamps_front = 0x89f780;
xm1_lamps_configuration = 0x69f8fc;
xm1_lamps_log = 0x726c74;
xm1_lamps_mask = 0x42574;
xm1_lamps_unmask = 0x4257c;
xm1_lamps_current_task = 0x723cb8;
xm1_lamps_timer_start = 0x69b328;
xm1_lamps_timer_cancel = 0x69b7a4;
xm1_lamps_output_allocate = 0x64fbc4;
xm1_lamps_output_start = 0x650738;
xm1_lamps_output_stop = 0x652b90;
xm1_lamps_output_release = 0x64fcc0;

MEMORY
{
  INITIALIZE (rx) : ORIGIN = 0x6a4c20, LENGTH = 0x6a4c94 - 0x6a4c20
  STOP (rx) : ORIGIN = 0x6a4c94, LENGTH = 0x6a4d84 - 0x6a4c94
  START (rx) : ORIGIN = 0x6a4d84, LENGTH = 0x6a561c - 0x6a4d84
  NOTHING (rx) : ORIGIN = 0x6a561c, LENGTH = 0x6a5634 - 0x6a561c
  FRONT (rx) : ORIGIN = 0x69c77c, LENGTH = 0x69c9f8 - 0x69c77c
  BLINK (rx) : ORIGIN = 0x6a4660, LENGTH = 0x6a4c20 - 0x6a4660
  STATE (rw) : ORIGIN = 0x916560, LENGTH = 0x9165b0 - 0x916560
}

SECTIONS
{
  .initialize : { KEEP(*(.text.xm1_lamps_initialize)) } > INITIALIZE
  .stop : { KEEP(*(.text.xm1_lamps_stop)) } > STOP
  .nothing : { KEEP(*(.text.xm1_lamps_nothing)) } > NOTHING
  .start : { KEEP(*(.text.xm1_lamps_start)) } > START
  .blink : { *(.text.*5blink* .text.*_ended) } > BLINK
  .front : { *(.text.*9set_front* .text.*5light* .text.*6darken* .text.*5limit*) } > FRONT
  .shared : { *(.text .text.* .rodata .rodata.*) } > START
  .state (NOLOAD) : { *(.bss.*STATE*) } > STATE
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > START
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(xm1_lamps_initialize == 0x6a4c20, "initialize moved")
ASSERT(xm1_lamps_stop == 0x6a4c94, "stop moved")
ASSERT(xm1_lamps_start == 0x6a4d84, "start moved")
ASSERT(xm1_lamps_nothing == 0x6a561c, "nothing moved")
ASSERT(SIZEOF(.forbidden) == 0, "initialized or unplaced writable data")
