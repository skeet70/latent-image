/* The port's DMA exchange over stock's body and end handlers in `[0x64c61c, 0x64d1f0)`, its entry at its stock address. */
ENTRY(xm1_serial_exchange)

xm1_serial_table = 0x409c2644;
xm1_serial_mask = 0x42574;
xm1_serial_unmask = 0x4257c;
xm1_serial_dma_close = 0x665424;
xm1_serial_dma_program = 0x665ac4;
xm1_serial_dma_start = 0x665540;
xm1_serial_dma_finish = 0x665760;
xm1_serial_dma_stop = 0x665880;

MEMORY
{
  EXCHANGE (rx) : ORIGIN = 0x64c61c, LENGTH = 0x64d1f0 - 0x64c61c
}

SECTIONS
{
  .exchange : { KEEP(*(.text.xm1_serial_exchange)) } > EXCHANGE
  .shared : { *(.text .text.* .rodata .rodata.*) } > EXCHANGE
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > EXCHANGE
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(xm1_serial_exchange == 0x64c61c, "exchange moved")
ASSERT(SIZEOF(.forbidden) == 0, "initialized or unplaced writable data")
