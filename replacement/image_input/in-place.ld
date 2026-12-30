/* The image input over stock's bodies in `[0x65df68, 0x665224)`, each entry's body at its stock address, what they share in
   `[0x664580, 0x664c28)` and behind three of the entries, and their state in stock's `[0x9431f8, 0x943248)`. */
ENTRY(xm1_image_input_start_up)

xm1_image_input_enter_critical = 0x7235d8;
xm1_image_input_leave_critical = 0x7236b0;
xm1_image_input_allocate_handle = 0x65722c;
xm1_image_input_attach_interrupt = 0x64e918;
xm1_image_input_detach_interrupt = 0x64eb20;

MEMORY
{
  ACQUIRE (rx) : ORIGIN = 0x65df68, LENGTH = 0x65e0c8 - 0x65df68
  RELEASE (rx) : ORIGIN = 0x65e0c8, LENGTH = 0x65e1c4 - 0x65e0c8
  STOP_ALL (rx) : ORIGIN = 0x65e1c4, LENGTH = 0x65e2c4 - 0x65e1c4
  DELIVER (rx) : ORIGIN = 0x65e2c4, LENGTH = 0x65e398 - 0x65e2c4
  WRITE_ROUTING (rx) : ORIGIN = 0x65e398, LENGTH = 0x65e7fc - 0x65e398
  READ_ROUTING (rx) : ORIGIN = 0x65e7fc, LENGTH = 0x65e950 - 0x65e7fc
  WRITE_SYNC (rx) : ORIGIN = 0x65e950, LENGTH = 0x65ed4c - 0x65e950
  WRITE_SENSOR_FORMAT (rx) : ORIGIN = 0x65ed4c, LENGTH = 0x65ef74 - 0x65ed4c
  READ_SENSOR_FORMAT (rx) : ORIGIN = 0x65ef74, LENGTH = 0x65f0c8 - 0x65ef74
  WRITE_DELIVERED_FORMAT (rx) : ORIGIN = 0x65f0c8, LENGTH = 0x65f3d8 - 0x65f0c8
  SET_FORMAT_BIT4 (rx) : ORIGIN = 0x65f3d8, LENGTH = 0x65f51c - 0x65f3d8
  WRITE_READOUT (rx) : ORIGIN = 0x65f51c, LENGTH = 0x65f7a4 - 0x65f51c
  READ_READOUT (rx) : ORIGIN = 0x65f7a4, LENGTH = 0x65f8bc - 0x65f7a4
  SET_LINE_LENGTH (rx) : ORIGIN = 0x65f8bc, LENGTH = 0x65f9c8 - 0x65f8bc
  WRITE_STAGE (rx) : ORIGIN = 0x65f9c8, LENGTH = 0x65fbf4 - 0x65f9c8
  READ_STAGE (rx) : ORIGIN = 0x65fbf4, LENGTH = 0x65fcb4 - 0x65fbf4
  SET_REGION_BIT7 (rx) : ORIGIN = 0x65fcb4, LENGTH = 0x65fd70 - 0x65fcb4
  WRITE_REGION_CONTROL (rx) : ORIGIN = 0x65fd70, LENGTH = 0x660040 - 0x65fd70
  WRITE_REGION (rx) : ORIGIN = 0x660040, LENGTH = 0x66026c - 0x660040
  READ_REGION (rx) : ORIGIN = 0x66026c, LENGTH = 0x66032c - 0x66026c
  SET_OFFSET (rx) : ORIGIN = 0x66032c, LENGTH = 0x660440 - 0x66032c
  DISABLE (rx) : ORIGIN = 0x660440, LENGTH = 0x66049c - 0x660440
  RESET (rx) : ORIGIN = 0x66049c, LENGTH = 0x660528 - 0x66049c
  CLEAR_HOLD (rx) : ORIGIN = 0x660528, LENGTH = 0x6605cc - 0x660528
  START_GENERATOR (rx) : ORIGIN = 0x6605cc, LENGTH = 0x6606d4 - 0x6605cc
  STOP_GENERATOR (rx) : ORIGIN = 0x6606d4, LENGTH = 0x66079c - 0x6606d4
  GENERATOR_RUNS (rx) : ORIGIN = 0x66079c, LENGTH = 0x660860 - 0x66079c
  WRITE_MODE (rx) : ORIGIN = 0x660860, LENGTH = 0x660ca0 - 0x660860
  WRITE_PERIOD (rx) : ORIGIN = 0x660ca0, LENGTH = 0x6611c4 - 0x660ca0
  WRITE_NEXT_PERIOD (rx) : ORIGIN = 0x6611c4, LENGTH = 0x661650 - 0x6611c4
  SEND_COMMANDS (rx) : ORIGIN = 0x661650, LENGTH = 0x6616f4 - 0x661650
  CANCEL_COMMANDS (rx) : ORIGIN = 0x6616f4, LENGTH = 0x661798 - 0x6616f4
  WRITE_TRANSFER (rx) : ORIGIN = 0x661798, LENGTH = 0x661d70 - 0x661798
  READ_REPLY (rx) : ORIGIN = 0x661d70, LENGTH = 0x661e78 - 0x661d70
  LINK_BUSY (rx) : ORIGIN = 0x661e78, LENGTH = 0x661f3c - 0x661e78
  SUBMIT_PLANE (rx) : ORIGIN = 0x661f3c, LENGTH = 0x662030 - 0x661f3c
  STOP_PLANE (rx) : ORIGIN = 0x662030, LENGTH = 0x6621a4 - 0x662030
  WRITE_PLANE (rx) : ORIGIN = 0x6621a4, LENGTH = 0x662748 - 0x6621a4
  READ_PLANE (rx) : ORIGIN = 0x662748, LENGTH = 0x662b60 - 0x662748
  WRITE_PLANE_UPDATE (rx) : ORIGIN = 0x662b60, LENGTH = 0x662e48 - 0x662b60
  START_UP (rx) : ORIGIN = 0x662e48, LENGTH = 0x662f10 - 0x662e48
  OPEN_CHANNEL (rx) : ORIGIN = 0x662f10, LENGTH = 0x662fcc - 0x662f10
  CLOSE_CHANNEL (rx) : ORIGIN = 0x662fcc, LENGTH = 0x663040 - 0x662fcc
  START_CHANNEL (rx) : ORIGIN = 0x663040, LENGTH = 0x663204 - 0x663040
  STOP_CHANNEL (rx) : ORIGIN = 0x663204, LENGTH = 0x663394 - 0x663204
  WRITE_COMMAND_MEMORY (rx) : ORIGIN = 0x663394, LENGTH = 0x66382c - 0x663394
  WRITE_RAW_MEMORY (rx) : ORIGIN = 0x66382c, LENGTH = 0x663ad0 - 0x66382c
  READ_RAW_MEMORY (rx) : ORIGIN = 0x663ad0, LENGTH = 0x663cdc - 0x663ad0
  STOP_OUTPUT (rx) : ORIGIN = 0x663cdc, LENGTH = 0x663d38 - 0x663cdc
  WRITE_OUTPUT (rx) : ORIGIN = 0x663d38, LENGTH = 0x6644c8 - 0x663d38
  REDIRECT_OUTPUT (rx) : ORIGIN = 0x6644c8, LENGTH = 0x664580 - 0x6644c8
  SHARED (rx) : ORIGIN = 0x664580, LENGTH = 0x664c28 - 0x664580
  FIRST_RAW_INTERRUPT (rx) : ORIGIN = 0x664c28, LENGTH = 0x664c80 - 0x664c28
  SECOND_RAW_INTERRUPT (rx) : ORIGIN = 0x664c80, LENGTH = 0x664cd8 - 0x664c80
  OUTPUT_INTERRUPT (rx) : ORIGIN = 0x664cd8, LENGTH = 0x664e14 - 0x664cd8
  SELECT_MONITOR_SOURCE (rx) : ORIGIN = 0x664e14, LENGTH = 0x664ea8 - 0x664e14
  WRITE_MONITOR (rx) : ORIGIN = 0x664ea8, LENGTH = 0x665088 - 0x664ea8
  READ_MONITOR (rx) : ORIGIN = 0x665088, LENGTH = 0x6651a4 - 0x665088
  PAUSE_RAW (rx) : ORIGIN = 0x6651a4, LENGTH = 0x6651c8 - 0x6651a4
  RESUME_RAW (rx) : ORIGIN = 0x6651c8, LENGTH = 0x665224 - 0x6651c8
  STATE (rw) : ORIGIN = 0x9431f8, LENGTH = 0x943248 - 0x9431f8
}

SECTIONS
{
  .acquire : { KEEP(*(.text.xm1_image_input_acquire)) } > ACQUIRE
  .release : { KEEP(*(.text.xm1_image_input_release)) } > RELEASE
  .stop_all : { KEEP(*(.text.xm1_image_input_stop_all)) } > STOP_ALL
  .deliver : { KEEP(*(.text.xm1_image_input_deliver)) } > DELIVER
  .write_routing : { KEEP(*(.text.xm1_image_input_write_routing)) } > WRITE_ROUTING
  .read_routing : { KEEP(*(.text.xm1_image_input_read_routing)) } > READ_ROUTING
  .write_sync : { KEEP(*(.text.xm1_image_input_write_sync)) } > WRITE_SYNC
  .write_sensor_format : { KEEP(*(.text.xm1_image_input_write_sensor_format)) } > WRITE_SENSOR_FORMAT
  .read_sensor_format : { KEEP(*(.text.xm1_image_input_read_sensor_format)) } > READ_SENSOR_FORMAT
  .write_delivered_format : { KEEP(*(.text.xm1_image_input_write_delivered_format)) } > WRITE_DELIVERED_FORMAT
  .set_format_bit4 : { KEEP(*(.text.xm1_image_input_set_format_bit4)) } > SET_FORMAT_BIT4
  .write_readout : { KEEP(*(.text.xm1_image_input_write_readout)) } > WRITE_READOUT
  .read_readout : { KEEP(*(.text.xm1_image_input_read_readout)) } > READ_READOUT
  .set_line_length : { KEEP(*(.text.xm1_image_input_set_line_length)) } > SET_LINE_LENGTH
  .write_stage : { KEEP(*(.text.xm1_image_input_write_stage)) } > WRITE_STAGE
  .read_stage : { KEEP(*(.text.xm1_image_input_read_stage)) } > READ_STAGE
  .set_region_bit7 : { KEEP(*(.text.xm1_image_input_set_region_bit7)) } > SET_REGION_BIT7
  .write_region_control : { KEEP(*(.text.xm1_image_input_write_region_control)) } > WRITE_REGION_CONTROL
  .write_region : { KEEP(*(.text.xm1_image_input_write_region)) } > WRITE_REGION
  .read_region : { KEEP(*(.text.xm1_image_input_read_region)) } > READ_REGION
  .set_offset : { KEEP(*(.text.xm1_image_input_set_offset)) } > SET_OFFSET
  .disable : { KEEP(*(.text.xm1_image_input_disable)) } > DISABLE
  .reset : { KEEP(*(.text.xm1_image_input_reset)) } > RESET
  .clear_hold : { KEEP(*(.text.xm1_image_input_clear_hold)) } > CLEAR_HOLD
  .start_generator : { KEEP(*(.text.xm1_image_input_start_generator)) } > START_GENERATOR
  .stop_generator : { KEEP(*(.text.xm1_image_input_stop_generator)) } > STOP_GENERATOR
  .generator_runs : { KEEP(*(.text.xm1_image_input_generator_runs)) } > GENERATOR_RUNS
  .write_mode : { KEEP(*(.text.xm1_image_input_write_mode)) } > WRITE_MODE
  .write_period : { KEEP(*(.text.xm1_image_input_write_period)) } > WRITE_PERIOD
  .write_next_period : { KEEP(*(.text.xm1_image_input_write_next_period)) } > WRITE_NEXT_PERIOD
  .send_commands : { KEEP(*(.text.xm1_image_input_send_commands)) } > SEND_COMMANDS
  .cancel_commands : { KEEP(*(.text.xm1_image_input_cancel_commands)) } > CANCEL_COMMANDS
  .write_transfer : { KEEP(*(.text.xm1_image_input_write_transfer)) } > WRITE_TRANSFER
  .read_reply : { KEEP(*(.text.xm1_image_input_read_reply)) } > READ_REPLY
  .link_busy : { KEEP(*(.text.xm1_image_input_link_busy)) } > LINK_BUSY
  .submit_plane : { KEEP(*(.text.xm1_image_input_submit_plane)) } > SUBMIT_PLANE
  .stop_plane : { KEEP(*(.text.xm1_image_input_stop_plane)) } > STOP_PLANE
  .write_plane : { KEEP(*(.text.xm1_image_input_write_plane)) } > WRITE_PLANE
  .read_plane : { KEEP(*(.text.xm1_image_input_read_plane)) } > READ_PLANE
  .write_plane_update : { KEEP(*(.text.xm1_image_input_write_plane_update)) } > WRITE_PLANE_UPDATE
  .start_up : { KEEP(*(.text.xm1_image_input_start_up)) } > START_UP
  .open_channel : { KEEP(*(.text.xm1_image_input_open_channel)) } > OPEN_CHANNEL
  .close_channel : { KEEP(*(.text.xm1_image_input_close_channel)) } > CLOSE_CHANNEL
  .start_channel : { KEEP(*(.text.xm1_image_input_start_channel)) } > START_CHANNEL
  .stop_channel : { KEEP(*(.text.xm1_image_input_stop_channel)) } > STOP_CHANNEL
  .write_command_memory : { KEEP(*(.text.xm1_image_input_write_command_memory)) } > WRITE_COMMAND_MEMORY
  .write_raw_memory : { KEEP(*(.text.xm1_image_input_write_raw_memory)) } > WRITE_RAW_MEMORY
  .read_raw_memory : { KEEP(*(.text.xm1_image_input_read_raw_memory)) } > READ_RAW_MEMORY
  .stop_output : { KEEP(*(.text.xm1_image_input_stop_output)) } > STOP_OUTPUT
  .write_output : { KEEP(*(.text.xm1_image_input_write_output)) } > WRITE_OUTPUT
  .redirect_output : { KEEP(*(.text.xm1_image_input_redirect_output)) } > REDIRECT_OUTPUT
  .first_raw_interrupt : { KEEP(*(.text.xm1_image_input_first_raw_interrupt)) } > FIRST_RAW_INTERRUPT
  .second_raw_interrupt : { KEEP(*(.text.xm1_image_input_second_raw_interrupt)) } > SECOND_RAW_INTERRUPT
  .output_interrupt : { KEEP(*(.text.xm1_image_input_output_interrupt)) } > OUTPUT_INTERRUPT
  .select_monitor_source : { KEEP(*(.text.xm1_image_input_select_monitor_source)) } > SELECT_MONITOR_SOURCE
  .write_monitor : { KEEP(*(.text.xm1_image_input_write_monitor)) } > WRITE_MONITOR
  .read_monitor : { KEEP(*(.text.xm1_image_input_read_monitor)) } > READ_MONITOR
  .pause_raw : { KEEP(*(.text.xm1_image_input_pause_raw)) } > PAUSE_RAW
  .resume_raw : { KEEP(*(.text.xm1_image_input_resume_raw)) } > RESUME_RAW
  .channel_starts : { *(.text.*8channels5start*) *(.text.*8channels4stop*) } > WRITE_PLANE
  .channel_waits : { *(.text.*8channels5reset*) *(.text.*8channels10await_rest*) } > READ_PLANE
  .channels : { *(.text.*8channels*) } > WRITE_OUTPUT
  .shared : { *(.text .text.* .rodata .rodata.*) } > SHARED
  .state (NOLOAD) : { *(.bss .bss.*) } > STATE
  .forbidden : { *(.data .data.* COMMON) } > SHARED
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(xm1_image_input_acquire == 0x65df68, "acquire moved")
ASSERT(xm1_image_input_release == 0x65e0c8, "release moved")
ASSERT(xm1_image_input_stop_all == 0x65e1c4, "stop_all moved")
ASSERT(xm1_image_input_deliver == 0x65e2c4, "deliver moved")
ASSERT(xm1_image_input_write_routing == 0x65e398, "write_routing moved")
ASSERT(xm1_image_input_read_routing == 0x65e7fc, "read_routing moved")
ASSERT(xm1_image_input_write_sync == 0x65e950, "write_sync moved")
ASSERT(xm1_image_input_write_sensor_format == 0x65ed4c, "write_sensor_format moved")
ASSERT(xm1_image_input_read_sensor_format == 0x65ef74, "read_sensor_format moved")
ASSERT(xm1_image_input_write_delivered_format == 0x65f0c8, "write_delivered_format moved")
ASSERT(xm1_image_input_set_format_bit4 == 0x65f3d8, "set_format_bit4 moved")
ASSERT(xm1_image_input_write_readout == 0x65f51c, "write_readout moved")
ASSERT(xm1_image_input_read_readout == 0x65f7a4, "read_readout moved")
ASSERT(xm1_image_input_set_line_length == 0x65f8bc, "set_line_length moved")
ASSERT(xm1_image_input_write_stage == 0x65f9c8, "write_stage moved")
ASSERT(xm1_image_input_read_stage == 0x65fbf4, "read_stage moved")
ASSERT(xm1_image_input_set_region_bit7 == 0x65fcb4, "set_region_bit7 moved")
ASSERT(xm1_image_input_write_region_control == 0x65fd70, "write_region_control moved")
ASSERT(xm1_image_input_write_region == 0x660040, "write_region moved")
ASSERT(xm1_image_input_read_region == 0x66026c, "read_region moved")
ASSERT(xm1_image_input_set_offset == 0x66032c, "set_offset moved")
ASSERT(xm1_image_input_disable == 0x660440, "disable moved")
ASSERT(xm1_image_input_reset == 0x66049c, "reset moved")
ASSERT(xm1_image_input_clear_hold == 0x660528, "clear_hold moved")
ASSERT(xm1_image_input_start_generator == 0x6605cc, "start_generator moved")
ASSERT(xm1_image_input_stop_generator == 0x6606d4, "stop_generator moved")
ASSERT(xm1_image_input_generator_runs == 0x66079c, "generator_runs moved")
ASSERT(xm1_image_input_write_mode == 0x660860, "write_mode moved")
ASSERT(xm1_image_input_write_period == 0x660ca0, "write_period moved")
ASSERT(xm1_image_input_write_next_period == 0x6611c4, "write_next_period moved")
ASSERT(xm1_image_input_send_commands == 0x661650, "send_commands moved")
ASSERT(xm1_image_input_cancel_commands == 0x6616f4, "cancel_commands moved")
ASSERT(xm1_image_input_write_transfer == 0x661798, "write_transfer moved")
ASSERT(xm1_image_input_read_reply == 0x661d70, "read_reply moved")
ASSERT(xm1_image_input_link_busy == 0x661e78, "link_busy moved")
ASSERT(xm1_image_input_submit_plane == 0x661f3c, "submit_plane moved")
ASSERT(xm1_image_input_stop_plane == 0x662030, "stop_plane moved")
ASSERT(xm1_image_input_write_plane == 0x6621a4, "write_plane moved")
ASSERT(xm1_image_input_read_plane == 0x662748, "read_plane moved")
ASSERT(xm1_image_input_write_plane_update == 0x662b60, "write_plane_update moved")
ASSERT(xm1_image_input_start_up == 0x662e48, "start_up moved")
ASSERT(xm1_image_input_open_channel == 0x662f10, "open_channel moved")
ASSERT(xm1_image_input_close_channel == 0x662fcc, "close_channel moved")
ASSERT(xm1_image_input_start_channel == 0x663040, "start_channel moved")
ASSERT(xm1_image_input_stop_channel == 0x663204, "stop_channel moved")
ASSERT(xm1_image_input_write_command_memory == 0x663394, "write_command_memory moved")
ASSERT(xm1_image_input_write_raw_memory == 0x66382c, "write_raw_memory moved")
ASSERT(xm1_image_input_read_raw_memory == 0x663ad0, "read_raw_memory moved")
ASSERT(xm1_image_input_stop_output == 0x663cdc, "stop_output moved")
ASSERT(xm1_image_input_write_output == 0x663d38, "write_output moved")
ASSERT(xm1_image_input_redirect_output == 0x6644c8, "redirect_output moved")
ASSERT(xm1_image_input_first_raw_interrupt == 0x664c28, "first_raw_interrupt moved")
ASSERT(xm1_image_input_second_raw_interrupt == 0x664c80, "second_raw_interrupt moved")
ASSERT(xm1_image_input_output_interrupt == 0x664cd8, "output_interrupt moved")
ASSERT(xm1_image_input_select_monitor_source == 0x664e14, "select_monitor_source moved")
ASSERT(xm1_image_input_write_monitor == 0x664ea8, "write_monitor moved")
ASSERT(xm1_image_input_read_monitor == 0x665088, "read_monitor moved")
ASSERT(xm1_image_input_pause_raw == 0x6651a4, "pause_raw moved")
ASSERT(xm1_image_input_resume_raw == 0x6651c8, "resume_raw moved")
ASSERT(SIZEOF(.forbidden) == 0, "initialized writable data")
