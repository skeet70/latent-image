/* The companion chip, its date and the pads over stock's bodies in `[0x6a5634, 0x6a6124)` and `[0x656788, 0x656a34)`, each
   entry at its stock address and other bodies where they fit. `0x6a59b8` is the persistence guard's word. */
ENTRY(xm1_clock_chip_start_kind)

xm1_clock_chip_state = 0x89f814;
xm1_clock_chip_serial_open = 0x64a65c;
xm1_clock_chip_serial_close = 0x64bd1c;
xm1_clock_chip_serial_start = 0x64bf40;
xm1_clock_chip_serial_stop = 0x64c1cc;
xm1_clock_chip_serial_send = 0x64c4e0;
xm1_clock_chip_serial_receive = 0x64d1f0;
xm1_clock_chip_serial_status = 0x64d29c;
xm1_clock_chip_configuration = 0x69f8fc;
xm1_clock_chip_mask = 0x42574;
xm1_clock_chip_unmask = 0x4257c;
xm1_clock_chip_yield = 0x723ce8;
xm1_clock_chip_guarded_write = 0x6a59b8;

MEMORY
{
  CONFIGURE (rx) : ORIGIN = 0x656788, LENGTH = 0x6568ec - 0x656788
  RELEASE (rx) : ORIGIN = 0x6568ec, LENGTH = 0x656a34 - 0x6568ec
  ANSWERS (rx) : ORIGIN = 0x6a5634, LENGTH = 0x6a573c - 0x6a5634
  SHARED (rx) : ORIGIN = 0x6a573c, LENGTH = 0x6a5920 - 0x6a573c
  READ (rx) : ORIGIN = 0x6a5920, LENGTH = 0x6a59b8 - 0x6a5920
  WRITE (rx) : ORIGIN = 0x6a59bc, LENGTH = 0x6a5b20 - 0x6a59bc
  ACKNOWLEDGE (rx) : ORIGIN = 0x6a5b20, LENGTH = 0x6a5be8 - 0x6a5b20
  SLEEP (rx) : ORIGIN = 0x6a5be8, LENGTH = 0x6a5c08 - 0x6a5be8
  OFF (rx) : ORIGIN = 0x6a5c08, LENGTH = 0x6a5c7c - 0x6a5c08
  ANNOUNCE (rx) : ORIGIN = 0x6a5c7c, LENGTH = 0x6a5ce8 - 0x6a5c7c
  DATE (rx) : ORIGIN = 0x6a5ce8, LENGTH = 0x6a5ed0 - 0x6a5ce8
  SET (rx) : ORIGIN = 0x6a5ed0, LENGTH = 0x6a5ff0 - 0x6a5ed0
  KIND (rx) : ORIGIN = 0x6a5ff0, LENGTH = 0x6a602c - 0x6a5ff0
  DONE0 (rx) : ORIGIN = 0x6a602c, LENGTH = 0x6a6050 - 0x6a602c
  DONE1 (rx) : ORIGIN = 0x6a6050, LENGTH = 0x6a6074 - 0x6a6050
  WAIT1 (rx) : ORIGIN = 0x6a6074, LENGTH = 0x6a60b4 - 0x6a6074
  WAIT0 (rx) : ORIGIN = 0x6a60b4, LENGTH = 0x6a6124 - 0x6a60b4
}

SECTIONS
{
  .configure : { KEEP(*(.text.configure_ports)) *(.text.xm1_clock_chip_write) } > CONFIGURE
  .release : { KEEP(*(.text.xm1_clock_chip_release_ports)) *(.text.*E4readBV_ .text.*days_in_month*) } > RELEASE
  .answers : { KEEP(*(.text.answers)) } > ANSWERS
  .read : { KEEP(*(.text.xm1_clock_chip_read)) } > READ
  .write : { KEEP(*(.text.guard_return)) *(.text.*5stock4date) } > WRITE
  .acknowledge : { KEEP(*(.text.acknowledge_start)) *(.text.xm1_clock_chip_kind) } > ACKNOWLEDGE
  .sleep : { KEEP(*(.text.announce_sleep)) } > SLEEP
  .off : { KEEP(*(.text.switch_off)) *(.text.xm1_clock_chip_set_functions) } > OFF
  .announce : { KEEP(*(.text.announce_off)) } > ANNOUNCE
  .date : { KEEP(*(.text.xm1_clock_chip_date_part)) *(.text.*5stock7counter) } > DATE
  .set : { KEEP(*(.text.xm1_clock_chip_set_date)) *(.text.*E5writeBV_) } > SET
  .kind : { KEEP(*(.text.start_kind)) } > KIND
  .done0 : { KEEP(*(.text.xm1_clock_chip_bus_done_0)) } > DONE0
  .done1 : { KEEP(*(.text.xm1_clock_chip_bus_done_1)) } > DONE1
  .wait1 : { KEEP(*(.text.xm1_clock_chip_wait_bus_1)) } > WAIT1
  .wait0 : { KEEP(*(.text.xm1_clock_chip_wait_bus_0)) } > WAIT0
  .shared : { *(.text .text.* .rodata .rodata.*) } > SHARED
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > SHARED
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(xm1_clock_chip_configure_ports == 0x656788, "the ports' start moved")
ASSERT(xm1_clock_chip_release_ports == 0x6568ec, "the ports' release moved")
ASSERT(xm1_clock_chip_answers == 0x6a5634 && SIZEOF(.answers) == 0x108, "the answers moved")
ASSERT(xm1_clock_chip_read == 0x6a5920, "the read moved")
ASSERT(xm1_clock_chip_guard_return == 0x6a59bc, "the guard's return moved")
ASSERT(xm1_clock_chip_acknowledged == 0x6a5b34, "the guard admits another return address")
ASSERT(xm1_clock_chip_announced == 0x6a5c90, "the guard admits another return address")
ASSERT(xm1_clock_chip_sleep_announced == 0x6a5c00, "the guard admits another return address")
ASSERT(xm1_clock_chip_announce_sleep == 0x6a5be8, "the sleep's entry moved")
ASSERT(xm1_clock_chip_switch_off == 0x6a5c08, "the switch-off moved")
ASSERT(xm1_clock_chip_date_part == 0x6a5ce8, "the date moved")
ASSERT(xm1_clock_chip_set_date == 0x6a5ed0, "the date's setting moved")
ASSERT(xm1_clock_chip_start_kind == 0x6a5ff0, "the kind of start moved")
ASSERT(xm1_clock_chip_bus_done_0 == 0x6a602c && xm1_clock_chip_bus_done_1 == 0x6a6050, "a handler moved")
ASSERT(xm1_clock_chip_wait_bus_1 == 0x6a6074 && xm1_clock_chip_wait_bus_0 == 0x6a60b4, "a wait moved")
ASSERT(SIZEOF(.forbidden) == 0, "initialized or unplaced writable data")
