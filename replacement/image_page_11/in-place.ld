/* The block at `0xfff11000` over stock's bodies in `[0xee8e88, 0xee92e4)`: each entry at its stock address, the rest in
   `[0xee8ed8, 0xee9248)`, and the telemetry in stock's copy of the tables, which the image loads as zeros. Stock's setters
   in `[0x6707a0, 0x671aa8)` have no caller left. */
ENTRY(xm1_image_page_11_reset)

MEMORY
{
  RESET (rx) : ORIGIN = 0xee8e88, LENGTH = 0xee8eb8 - 0xee8e88
  STOP (rx) : ORIGIN = 0xee8eb8, LENGTH = 0xee8ed8 - 0xee8eb8
  CONFIGURE (rx) : ORIGIN = 0xee9248, LENGTH = 0xee9280 - 0xee9248
  PREPARE (rx) : ORIGIN = 0xee9280, LENGTH = 0xee92a8 - 0xee9280
  START (rx) : ORIGIN = 0xee92d0, LENGTH = 0xee92e4 - 0xee92d0
  REST (rx) : ORIGIN = 0xee8ed8, LENGTH = 0xee9248 - 0xee8ed8
  STATE (rw) : ORIGIN = 0x169b3b4, LENGTH = 0x169b3f4 - 0x169b3b4
}

SECTIONS
{
  .panics : { *(.text.*panicking*) } > REST
  .reset : { KEEP(*(.text.xm1_image_page_11_reset)) } > RESET
  .stop : { KEEP(*(.text.xm1_image_page_11_stop)) } > STOP
  .configure : { KEEP(*(.text.xm1_image_page_11_configure)) } > CONFIGURE
  .prepare : { KEEP(*(.text.xm1_image_page_11_prepare)) } > PREPARE
  .start : { KEEP(*(.text.xm1_image_page_11_start)) } > START
  .rest : { *(.text .text.* .rodata .rodata.*) } > REST
  .state (NOLOAD) : { *(.bss .bss.*) } > STATE
  .forbidden : { *(.data .data.* COMMON) } > REST
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(xm1_image_page_11_reset == 0xee8e88, "reset moved")
ASSERT(xm1_image_page_11_stop == 0xee8eb8, "stop moved")
ASSERT(xm1_image_page_11_configure == 0xee9248, "configure moved")
ASSERT(xm1_image_page_11_prepare == 0xee9280, "prepare moved")
ASSERT(xm1_image_page_11_start == 0xee92d0, "start moved")
ASSERT(SIZEOF(.panics) == 0, "a panic path")
ASSERT(SIZEOF(.forbidden) == 0, "writable data")
