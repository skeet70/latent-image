/* The output channels over stock's bodies in `[0x671aa8, 0x6742cc)`, each entry's body at its stock address, what they share
   behind four of them, their channels in stock's `[0x95ca48, 0x95ca68)`, which the image loads as zeros, and their
   telemetry behind stock's table loader. The session stays in stock's record at `0x820f30`. */
ENTRY(xm1_image_outputs_acquire)

xm1_image_outputs_enter_critical = 0x7235d8;
xm1_image_outputs_leave_critical = 0x7236b0;
xm1_image_outputs_allocate_handle = 0x65722c;
xm1_image_outputs_attach_interrupt = 0x64e918;
xm1_image_outputs_detach_interrupt = 0x64eb20;

MEMORY
{
  ACQUIRE (rx) : ORIGIN = 0x671aa8, LENGTH = 0x671bf8 - 0x671aa8
  RELEASE (rx) : ORIGIN = 0x671bf8, LENGTH = 0x671cc0 - 0x671bf8
  RESET_ALL (rx) : ORIGIN = 0x671cc0, LENGTH = 0x671e50 - 0x671cc0
  SET_BIT16 (rx) : ORIGIN = 0x671e50, LENGTH = 0x671eec - 0x671e50
  WRITE_DIMENSIONS (rx) : ORIGIN = 0x671eec, LENGTH = 0x672044 - 0x671eec
  READ_DIMENSIONS (rx) : ORIGIN = 0x672044, LENGTH = 0x6720d8 - 0x672044
  WRITE_GEOMETRY (rx) : ORIGIN = 0x6720d8, LENGTH = 0x6721e8 - 0x6720d8
  READ_GEOMETRY (rx) : ORIGIN = 0x6721e8, LENGTH = 0x6722ec - 0x6721e8
  WRITE_FIRST_OFFSET (rx) : ORIGIN = 0x6722ec, LENGTH = 0x6724a8 - 0x6722ec
  WRITE_SECOND_OFFSET (rx) : ORIGIN = 0x6724a8, LENGTH = 0x6725e0 - 0x6724a8
  READ_SECOND_OFFSET (rx) : ORIGIN = 0x6725e0, LENGTH = 0x67266c - 0x6725e0
  WRITE_THIRD_OFFSET (rx) : ORIGIN = 0x67266c, LENGTH = 0x672830 - 0x67266c
  WRITE_WINDOW (rx) : ORIGIN = 0x672830, LENGTH = 0x672a50 - 0x672830
  READ_WINDOW (rx) : ORIGIN = 0x672a50, LENGTH = 0x672b2c - 0x672a50
  LOAD_TABLE (rx) : ORIGIN = 0x672b2c, LENGTH = 0x672c78 - 0x672b2c
  WRITE_SECONDARY_GEOMETRY (rx) : ORIGIN = 0x672c84, LENGTH = 0x672fcc - 0x672c84
  READ_SECONDARY_GEOMETRY (rx) : ORIGIN = 0x672fcc, LENGTH = 0x6730b4 - 0x672fcc
  WRITE_READBACK (rx) : ORIGIN = 0x6730b4, LENGTH = 0x6732f0 - 0x6730b4
  READ_READBACK (rx) : ORIGIN = 0x6732f0, LENGTH = 0x6734d4 - 0x6732f0
  WRITE_ADDRESS (rx) : ORIGIN = 0x6734d4, LENGTH = 0x6736b4 - 0x6734d4
  READ_ADDRESS (rx) : ORIGIN = 0x6736b4, LENGTH = 0x67395c - 0x6736b4
  WRITE_NIBBLES (rx) : ORIGIN = 0x67395c, LENGTH = 0x673a6c - 0x67395c
  READ_NIBBLES (rx) : ORIGIN = 0x673a6c, LENGTH = 0x673af8 - 0x673a6c
  OPEN_CHANNEL (rx) : ORIGIN = 0x673af8, LENGTH = 0x673b90 - 0x673af8
  CLOSE_CHANNEL (rx) : ORIGIN = 0x673b90, LENGTH = 0x673c28 - 0x673b90
  START_CHANNEL (rx) : ORIGIN = 0x673c28, LENGTH = 0x673db8 - 0x673c28
  STOP_CHANNEL (rx) : ORIGIN = 0x673db8, LENGTH = 0x673f1c - 0x673db8
  RESET (rx) : ORIGIN = 0x673f1c, LENGTH = 0x674254 - 0x673f1c
  FIRST_INTERRUPT (rx) : ORIGIN = 0x674254, LENGTH = 0x674290 - 0x674254
  SECOND_INTERRUPT (rx) : ORIGIN = 0x674290, LENGTH = 0x6742cc - 0x674290
  CHANNELS (rw) : ORIGIN = 0x95ca48, LENGTH = 0x95ca68 - 0x95ca48
  TELEMETRY (rwx) : ORIGIN = 0x672c78, LENGTH = 0x672c84 - 0x672c78
}

SECTIONS
{
  .panics : { *(.text.*panicking*) } > WRITE_SECONDARY_GEOMETRY
  .acquire : { KEEP(*(.text.xm1_image_outputs_acquire)) } > ACQUIRE
  .release : { KEEP(*(.text.xm1_image_outputs_release)) } > RELEASE
  .reset_all : { KEEP(*(.text.xm1_image_outputs_reset_all)) } > RESET_ALL
  .set_bit16 : { KEEP(*(.text.xm1_image_outputs_set_bit16)) } > SET_BIT16
  .write_dimensions : { KEEP(*(.text.xm1_image_outputs_write_dimensions)) } > WRITE_DIMENSIONS
  .read_dimensions : { KEEP(*(.text.xm1_image_outputs_read_dimensions)) } > READ_DIMENSIONS
  .write_geometry : { KEEP(*(.text.xm1_image_outputs_write_geometry)) } > WRITE_GEOMETRY
  .read_geometry : { KEEP(*(.text.xm1_image_outputs_read_geometry)) } > READ_GEOMETRY
  .write_first_offset : { KEEP(*(.text.xm1_image_outputs_write_first_offset)) } > WRITE_FIRST_OFFSET
  .write_second_offset : { KEEP(*(.text.xm1_image_outputs_write_second_offset)) } > WRITE_SECOND_OFFSET
  .read_second_offset : { KEEP(*(.text.xm1_image_outputs_read_second_offset)) } > READ_SECOND_OFFSET
  .write_third_offset : { KEEP(*(.text.xm1_image_outputs_write_third_offset)) } > WRITE_THIRD_OFFSET
  .write_window : { KEEP(*(.text.xm1_image_outputs_write_window)) } > WRITE_WINDOW
  .read_window : { KEEP(*(.text.xm1_image_outputs_read_window)) } > READ_WINDOW
  .load_table : { KEEP(*(.text.xm1_image_outputs_load_table)) } > LOAD_TABLE
  .write_secondary_geometry : { KEEP(*(.text.xm1_image_outputs_write_secondary_geometry)) } > WRITE_SECONDARY_GEOMETRY
  .read_secondary_geometry : { KEEP(*(.text.xm1_image_outputs_read_secondary_geometry)) } > READ_SECONDARY_GEOMETRY
  .write_readback : { KEEP(*(.text.xm1_image_outputs_write_readback)) } > WRITE_READBACK
  .read_readback : { KEEP(*(.text.xm1_image_outputs_read_readback)) } > READ_READBACK
  .write_address : { KEEP(*(.text.xm1_image_outputs_write_address)) } > WRITE_ADDRESS
  .read_address : { KEEP(*(.text.xm1_image_outputs_read_address)) } > READ_ADDRESS
  .write_nibbles : { KEEP(*(.text.xm1_image_outputs_write_nibbles)) } > WRITE_NIBBLES
  .read_nibbles : { KEEP(*(.text.xm1_image_outputs_read_nibbles)) } > READ_NIBBLES
  .open_channel : { KEEP(*(.text.xm1_image_outputs_open_channel)) } > OPEN_CHANNEL
  .close_channel : { KEEP(*(.text.xm1_image_outputs_close_channel)) } > CLOSE_CHANNEL
  .start_channel : { KEEP(*(.text.xm1_image_outputs_start_channel)) } > START_CHANNEL
  .stop_channel : { KEEP(*(.text.xm1_image_outputs_stop_channel)) } > STOP_CHANNEL
  .reset : { KEEP(*(.text.xm1_image_outputs_reset)) } > RESET
  .first_interrupt : { KEEP(*(.text.xm1_image_outputs_first_interrupt)) } > FIRST_INTERRUPT
  .second_interrupt : { KEEP(*(.text.xm1_image_outputs_second_interrupt)) } > SECOND_INTERRUPT
  .pairs : { *(.text.*7readers*) } > READ_READBACK
  .waits : { *(.text.*8channels*) *(.text.*12await_device*) } > WRITE_READBACK
  .sessions : { *(.text.*7imaging*) } > WRITE_FIRST_OFFSET
  .shared : { *(.text .text.* .rodata .rodata.*) } > WRITE_SECONDARY_GEOMETRY
  .channels (NOLOAD) : { *(.bss.channels) } > CHANNELS
  .telemetry : { *(.data.telemetry) } > TELEMETRY
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > WRITE_SECONDARY_GEOMETRY
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(xm1_image_outputs_acquire == 0x671aa8, "acquire moved")
ASSERT(xm1_image_outputs_release == 0x671bf8, "release moved")
ASSERT(xm1_image_outputs_reset_all == 0x671cc0, "reset_all moved")
ASSERT(xm1_image_outputs_set_bit16 == 0x671e50, "set_bit16 moved")
ASSERT(xm1_image_outputs_write_dimensions == 0x671eec, "write_dimensions moved")
ASSERT(xm1_image_outputs_read_dimensions == 0x672044, "read_dimensions moved")
ASSERT(xm1_image_outputs_write_geometry == 0x6720d8, "write_geometry moved")
ASSERT(xm1_image_outputs_read_geometry == 0x6721e8, "read_geometry moved")
ASSERT(xm1_image_outputs_write_first_offset == 0x6722ec, "write_first_offset moved")
ASSERT(xm1_image_outputs_write_second_offset == 0x6724a8, "write_second_offset moved")
ASSERT(xm1_image_outputs_read_second_offset == 0x6725e0, "read_second_offset moved")
ASSERT(xm1_image_outputs_write_third_offset == 0x67266c, "write_third_offset moved")
ASSERT(xm1_image_outputs_write_window == 0x672830, "write_window moved")
ASSERT(xm1_image_outputs_read_window == 0x672a50, "read_window moved")
ASSERT(xm1_image_outputs_load_table == 0x672b2c, "load_table moved")
ASSERT(xm1_image_outputs_write_secondary_geometry == 0x672c84, "write_secondary_geometry moved")
ASSERT(xm1_image_outputs_read_secondary_geometry == 0x672fcc, "read_secondary_geometry moved")
ASSERT(xm1_image_outputs_write_readback == 0x6730b4, "write_readback moved")
ASSERT(xm1_image_outputs_read_readback == 0x6732f0, "read_readback moved")
ASSERT(xm1_image_outputs_write_address == 0x6734d4, "write_address moved")
ASSERT(xm1_image_outputs_read_address == 0x6736b4, "read_address moved")
ASSERT(xm1_image_outputs_write_nibbles == 0x67395c, "write_nibbles moved")
ASSERT(xm1_image_outputs_read_nibbles == 0x673a6c, "read_nibbles moved")
ASSERT(xm1_image_outputs_open_channel == 0x673af8, "open_channel moved")
ASSERT(xm1_image_outputs_close_channel == 0x673b90, "close_channel moved")
ASSERT(xm1_image_outputs_start_channel == 0x673c28, "start_channel moved")
ASSERT(xm1_image_outputs_stop_channel == 0x673db8, "stop_channel moved")
ASSERT(xm1_image_outputs_reset == 0x673f1c, "reset moved")
ASSERT(xm1_image_outputs_first_interrupt == 0x674254, "first_interrupt moved")
ASSERT(xm1_image_outputs_second_interrupt == 0x674290, "second_interrupt moved")
ASSERT(SIZEOF(.panics) == 0, "a panic path")
ASSERT(SIZEOF(.forbidden) == 0, "initialized writable data")
