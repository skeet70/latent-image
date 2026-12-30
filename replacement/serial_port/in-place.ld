/* The serial port driver over stock's bodies in `[0x64a65c, 0x64c61c)` and `[0x64d1f0, 0x64d430)`, each entry's body at
   its stock address. */
ENTRY(xm1_serial_open)

xm1_serial_table = 0x409c2644;
xm1_serial_enter_critical = 0x7235d8;
xm1_serial_leave_critical = 0x7236b0;
xm1_serial_mask = 0x42574;
xm1_serial_unmask = 0x4257c;
xm1_serial_wait = 0x724b68;
xm1_serial_signal = 0x724c00;
xm1_serial_spin = 0x723ffc;
xm1_serial_allocate_handle = 0x65722c;
xm1_serial_dma_open = 0x665304;
xm1_serial_dma_close = 0x665424;
xm1_serial_dma_stop = 0x665880;

MEMORY
{
  OPEN (rx) : ORIGIN = 0x64a65c, LENGTH = 0x64bd1c - 0x64a65c
  CLOSE (rx) : ORIGIN = 0x64bd1c, LENGTH = 0x64bf40 - 0x64bd1c
  START (rx) : ORIGIN = 0x64bf40, LENGTH = 0x64c1cc - 0x64bf40
  STOP (rx) : ORIGIN = 0x64c1cc, LENGTH = 0x64c4e0 - 0x64c1cc
  SEND (rx) : ORIGIN = 0x64c4e0, LENGTH = 0x64c61c - 0x64c4e0
  RECEIVE (rx) : ORIGIN = 0x64d1f0, LENGTH = 0x64d29c - 0x64d1f0
  STATUS (rx) : ORIGIN = 0x64d29c, LENGTH = 0x64d430 - 0x64d29c
}

SECTIONS
{
  .close : { KEEP(*(.text.xm1_serial_close)) } > CLOSE
  .start : { KEEP(*(.text.xm1_serial_start)) } > START
  .stop : { KEEP(*(.text.xm1_serial_stop)) } > STOP
  .send : { KEEP(*(.text.xm1_serial_send)) } > SEND
  .receive : { KEEP(*(.text.xm1_serial_receive)) } > RECEIVE
  .status : { KEEP(*(.text.xm1_serial_status)) } > STATUS
  .open : { KEEP(*(.text.xm1_serial_open)) } > OPEN
  .shared : { *(.text .text.* .rodata .rodata.*) } > OPEN
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > OPEN
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(xm1_serial_open == 0x64a65c, "open moved")
ASSERT(xm1_serial_close == 0x64bd1c, "close moved")
ASSERT(xm1_serial_start == 0x64bf40, "start moved")
ASSERT(xm1_serial_stop == 0x64c1cc, "stop moved")
ASSERT(xm1_serial_send == 0x64c4e0, "send moved")
ASSERT(xm1_serial_receive == 0x64d1f0, "receive moved")
ASSERT(xm1_serial_status == 0x64d29c, "status moved")
ASSERT(SIZEOF(.forbidden) == 0, "initialized or unplaced writable data")
