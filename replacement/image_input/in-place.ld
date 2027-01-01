/* The image input over stock's bodies in `[0x65df68, 0x665224)`, each entry's body at its stock address, what they share in
   `[0x660528, 0x661f3c)`, and their state in stock's `[0x9431f8, 0x943248)`. Task 47's routes lie at their stock addresses in
   `[0xef0874, 0xef2150)`, and their state in `[0x169c00c, 0x169c040)`. */
ENTRY(xm1_image_input_start_up)

xm1_image_input_enter_critical = 0x7235d8;
xm1_image_input_leave_critical = 0x7236b0;
xm1_image_input_allocate_handle = 0x65722c;
xm1_image_input_attach_interrupt = 0x64e918;
xm1_image_input_detach_interrupt = 0x64eb20;
xm1_image_input_clean_cache = 0x740e3c;
xm1_image_input_configure_planes = 0xef1300;

MEMORY
{
  ACQUIRE (rx) : ORIGIN = 0x65df68, LENGTH = 0x65e0c8 - 0x65df68
  RELEASE (rx) : ORIGIN = 0x65e0c8, LENGTH = 0x65e1c4 - 0x65e0c8
  STOP_ALL (rx) : ORIGIN = 0x65e1c4, LENGTH = 0x65e2c4 - 0x65e1c4
  DELIVER (rx) : ORIGIN = 0x65e2c4, LENGTH = 0x65e398 - 0x65e2c4
  WRITE_DELIVERED_FORMAT (rx) : ORIGIN = 0x65f0c8, LENGTH = 0x65f3d8 - 0x65f0c8
  SET_FORMAT_BIT4 (rx) : ORIGIN = 0x65f3d8, LENGTH = 0x65f51c - 0x65f3d8
  WRITE_READOUT (rx) : ORIGIN = 0x65f51c, LENGTH = 0x65f7a4 - 0x65f51c
  READ_READOUT (rx) : ORIGIN = 0x65f7a4, LENGTH = 0x65f8bc - 0x65f7a4
  WRITE_STAGE (rx) : ORIGIN = 0x65f9c8, LENGTH = 0x65fbf4 - 0x65f9c8
  READ_STAGE (rx) : ORIGIN = 0x65fbf4, LENGTH = 0x65fcb4 - 0x65fbf4
  SET_REGION_BIT7 (rx) : ORIGIN = 0x65fcb4, LENGTH = 0x65fd70 - 0x65fcb4
  WRITE_REGION_CONTROL (rx) : ORIGIN = 0x65fd70, LENGTH = 0x660040 - 0x65fd70
  WRITE_REGION (rx) : ORIGIN = 0x660040, LENGTH = 0x66026c - 0x660040
  READ_REGION (rx) : ORIGIN = 0x66026c, LENGTH = 0x66032c - 0x66026c
  SET_OFFSET (rx) : ORIGIN = 0x66032c, LENGTH = 0x660440 - 0x66032c
  RESET (rx) : ORIGIN = 0x66049c, LENGTH = 0x660528 - 0x66049c
  SHARED (rx) : ORIGIN = 0x660528, LENGTH = 0x661f3c - 0x660528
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
  WRITE_RAW_MEMORY (rx) : ORIGIN = 0x66382c, LENGTH = 0x663ad0 - 0x66382c
  READ_RAW_MEMORY (rx) : ORIGIN = 0x663ad0, LENGTH = 0x663cdc - 0x663ad0
  STOP_OUTPUT (rx) : ORIGIN = 0x663cdc, LENGTH = 0x663d38 - 0x663cdc
  WRITE_OUTPUT (rx) : ORIGIN = 0x663d38, LENGTH = 0x6644c8 - 0x663d38
  REDIRECT_OUTPUT (rx) : ORIGIN = 0x6644c8, LENGTH = 0x664580 - 0x6644c8
  FIRST_RAW_INTERRUPT (rx) : ORIGIN = 0x664c28, LENGTH = 0x664c80 - 0x664c28
  SECOND_RAW_INTERRUPT (rx) : ORIGIN = 0x664c80, LENGTH = 0x664cd8 - 0x664c80
  OUTPUT_INTERRUPT (rx) : ORIGIN = 0x664cd8, LENGTH = 0x664e14 - 0x664cd8
  SELECT_MONITOR_SOURCE (rx) : ORIGIN = 0x664e14, LENGTH = 0x664ea8 - 0x664e14
  WRITE_MONITOR (rx) : ORIGIN = 0x664ea8, LENGTH = 0x665088 - 0x664ea8
  READ_MONITOR (rx) : ORIGIN = 0x665088, LENGTH = 0x6651a4 - 0x665088
  PAUSE_RAW (rx) : ORIGIN = 0x6651a4, LENGTH = 0x6651c8 - 0x6651a4
  RESUME_RAW (rx) : ORIGIN = 0x6651c8, LENGTH = 0x665224 - 0x6651c8
  ROUTES_DISABLE (rx) : ORIGIN = 0xef0874, LENGTH = 0xef0890 - 0xef0874
  ROUTES_RELEASE_GENERATOR (rx) : ORIGIN = 0xef0890, LENGTH = 0xef08f0 - 0xef0890
  ROUTES_START_GENERATOR (rx) : ORIGIN = 0xef08f0, LENGTH = 0xef0910 - 0xef08f0
  ROUTES_STOP_GENERATOR (rx) : ORIGIN = 0xef0910, LENGTH = 0xef0930 - 0xef0910
  ROUTES_WRITE_MODE (rx) : ORIGIN = 0xef0930, LENGTH = 0xef09dc - 0xef0930
  ROUTES_WRITE_PERIOD (rx) : ORIGIN = 0xef09dc, LENGTH = 0xef0a44 - 0xef09dc
  ROUTES_WRITE_NEXT_PERIOD (rx) : ORIGIN = 0xef0a44, LENGTH = 0xef0aac - 0xef0a44
  ROUTES_OPEN (rx) : ORIGIN = 0xef0aac, LENGTH = 0xef0ba0 - 0xef0aac
  ROUTES_WRITE_REGISTER (rx) : ORIGIN = 0xef0ba0, LENGTH = 0xef0cbc - 0xef0ba0
  ROUTES_READ_REGISTER (rx) : ORIGIN = 0xef0cbc, LENGTH = 0xef0e20 - 0xef0cbc
  ROUTES_SEND_LIST (rx) : ORIGIN = 0xef0e20, LENGTH = 0xef0f8c - 0xef0e20
  ROUTES_CANCEL (rx) : ORIGIN = 0xef0f8c, LENGTH = 0xef1014 - 0xef0f8c
  ROUTES_PREPARE_COMMAND (rx) : ORIGIN = 0xef1014, LENGTH = 0xef10c0 - 0xef1014
  ROUTES_SEND_PREPARED (rx) : ORIGIN = 0xef10c0, LENGTH = 0xef10f0 - 0xef10c0
  ROUTES_FINISH (rx) : ORIGIN = 0xef10f0, LENGTH = 0xef116c - 0xef10f0
  ROUTES_PLANE_SET (rx) : ORIGIN = 0xef116c, LENGTH = 0xef12ac - 0xef116c
  ROUTES_SUBMIT_PLANES (rx) : ORIGIN = 0xef12ac, LENGTH = 0xef12f0 - 0xef12ac
  ROUTES_READ_BIT31 (rx) : ORIGIN = 0xef1b3c, LENGTH = 0xef1c44 - 0xef1b3c
  ROUTES_CONFIGURE_PLANES (rx) : ORIGIN = 0xef1c44, LENGTH = 0xef1cd8 - 0xef1c44
  ROUTES_WRITE_ROUTING (rx) : ORIGIN = 0xef1cd8, LENGTH = 0xef1e68 - 0xef1cd8
  ROUTES_WRITE_SYNC (rx) : ORIGIN = 0xef1e68, LENGTH = 0xef1f94 - 0xef1e68
  ROUTES_WRITE_SENSOR_FORMAT (rx) : ORIGIN = 0xef1f94, LENGTH = 0xef20b4 - 0xef1f94
  ROUTES_SET_FORMAT_BIT4 (rx) : ORIGIN = 0xef20b4, LENGTH = 0xef2114 - 0xef20b4
  ROUTES_SET_LINE_LENGTH (rx) : ORIGIN = 0xef2114, LENGTH = 0xef2150 - 0xef2114
  COMMANDS (rw) : ORIGIN = 0x169c00c, LENGTH = 0x169c040 - 0x169c00c
  STATE (rw) : ORIGIN = 0x9431f8, LENGTH = 0x943248 - 0x9431f8
}

SECTIONS
{
  .panics : { *(.text.*panicking*) } > SHARED
  .acquire : { KEEP(*(.text.xm1_image_input_acquire)) } > ACQUIRE
  .release : { KEEP(*(.text.xm1_image_input_release)) } > RELEASE
  .stop_all : { KEEP(*(.text.xm1_image_input_stop_all)) } > STOP_ALL
  .deliver : { KEEP(*(.text.xm1_image_input_deliver)) } > DELIVER
  .write_delivered_format : { KEEP(*(.text.xm1_image_input_write_delivered_format)) } > WRITE_DELIVERED_FORMAT
  .set_format_bit4 : { KEEP(*(.text.xm1_image_input_set_format_bit4)) } > SET_FORMAT_BIT4
  .write_readout : { KEEP(*(.text.xm1_image_input_write_readout)) } > WRITE_READOUT
  .read_readout : { KEEP(*(.text.xm1_image_input_read_readout)) } > READ_READOUT
  .write_stage : { KEEP(*(.text.xm1_image_input_write_stage)) } > WRITE_STAGE
  .read_stage : { KEEP(*(.text.xm1_image_input_read_stage)) } > READ_STAGE
  .set_region_bit7 : { KEEP(*(.text.xm1_image_input_set_region_bit7)) } > SET_REGION_BIT7
  .write_region_control : { KEEP(*(.text.xm1_image_input_write_region_control)) } > WRITE_REGION_CONTROL
  .write_region : { KEEP(*(.text.xm1_image_input_write_region)) } > WRITE_REGION
  .read_region : { KEEP(*(.text.xm1_image_input_read_region)) } > READ_REGION
  .set_offset : { KEEP(*(.text.xm1_image_input_set_offset)) } > SET_OFFSET
  .reset : { KEEP(*(.text.xm1_image_input_reset)) } > RESET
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
  .routes_disable : { KEEP(*(.text.xm1_image_routes_disable)) } > ROUTES_DISABLE
  .routes_release_generator : { KEEP(*(.text.xm1_image_routes_release_generator)) } > ROUTES_RELEASE_GENERATOR
  .routes_start_generator : { KEEP(*(.text.xm1_image_routes_start_generator)) } > ROUTES_START_GENERATOR
  .routes_stop_generator : { KEEP(*(.text.xm1_image_routes_stop_generator)) } > ROUTES_STOP_GENERATOR
  .routes_write_mode : { KEEP(*(.text.xm1_image_routes_write_mode)) } > ROUTES_WRITE_MODE
  .routes_write_period : { KEEP(*(.text.xm1_image_routes_write_period)) } > ROUTES_WRITE_PERIOD
  .routes_write_next_period : { KEEP(*(.text.xm1_image_routes_write_next_period)) } > ROUTES_WRITE_NEXT_PERIOD
  .routes_open : { KEEP(*(.text.xm1_image_routes_open)) } > ROUTES_OPEN
  .routes_write_register : { KEEP(*(.text.xm1_image_routes_write_register)) } > ROUTES_WRITE_REGISTER
  .routes_read_register : { KEEP(*(.text.xm1_image_routes_read_register)) } > ROUTES_READ_REGISTER
  .routes_send_list : { KEEP(*(.text.xm1_image_routes_send_list)) } > ROUTES_SEND_LIST
  .routes_cancel : { KEEP(*(.text.xm1_image_routes_cancel)) } > ROUTES_CANCEL
  .routes_prepare_command : { KEEP(*(.text.xm1_image_routes_prepare_command)) } > ROUTES_PREPARE_COMMAND
  .routes_send_prepared : { KEEP(*(.text.xm1_image_routes_send_prepared)) } > ROUTES_SEND_PREPARED
  .routes_finish : { KEEP(*(.text.xm1_image_routes_finish)) } > ROUTES_FINISH
  .routes_plane_set : { KEEP(*(.text.xm1_image_routes_plane_set)) } > ROUTES_PLANE_SET
  .routes_submit_planes : { KEEP(*(.text.xm1_image_routes_submit_planes)) } > ROUTES_SUBMIT_PLANES
  .routes_read_bit31 : { KEEP(*(.text.xm1_image_routes_read_bit31)) } > ROUTES_READ_BIT31
  .routes_configure_planes : { KEEP(*(.text.xm1_image_routes_configure_planes)) } > ROUTES_CONFIGURE_PLANES
  .routes_write_routing : { KEEP(*(.text.xm1_image_routes_write_routing)) } > ROUTES_WRITE_ROUTING
  .routes_write_sync : { KEEP(*(.text.xm1_image_routes_write_sync)) } > ROUTES_WRITE_SYNC
  .routes_write_sensor_format : { KEEP(*(.text.xm1_image_routes_write_sensor_format)) } > ROUTES_WRITE_SENSOR_FORMAT
  .routes_set_format_bit4 : { KEEP(*(.text.xm1_image_routes_set_format_bit4)) } > ROUTES_SET_FORMAT_BIT4
  .routes_set_line_length : { KEEP(*(.text.xm1_image_routes_set_line_length)) } > ROUTES_SET_LINE_LENGTH
  .shared : { *(.text .text.* .rodata .rodata.*) } > SHARED
  .commands (NOLOAD) : { *(.bss.commands) } > COMMANDS
  .state (NOLOAD) : { *(.bss .bss.*) } > STATE
  .forbidden : { *(.data .data.* COMMON) } > SHARED
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(xm1_image_input_acquire == 0x65df68, "acquire moved")
ASSERT(xm1_image_input_release == 0x65e0c8, "release moved")
ASSERT(xm1_image_input_stop_all == 0x65e1c4, "stop_all moved")
ASSERT(xm1_image_input_deliver == 0x65e2c4, "deliver moved")
ASSERT(xm1_image_input_write_delivered_format == 0x65f0c8, "write_delivered_format moved")
ASSERT(xm1_image_input_set_format_bit4 == 0x65f3d8, "set_format_bit4 moved")
ASSERT(xm1_image_input_write_readout == 0x65f51c, "write_readout moved")
ASSERT(xm1_image_input_read_readout == 0x65f7a4, "read_readout moved")
ASSERT(xm1_image_input_write_stage == 0x65f9c8, "write_stage moved")
ASSERT(xm1_image_input_read_stage == 0x65fbf4, "read_stage moved")
ASSERT(xm1_image_input_set_region_bit7 == 0x65fcb4, "set_region_bit7 moved")
ASSERT(xm1_image_input_write_region_control == 0x65fd70, "write_region_control moved")
ASSERT(xm1_image_input_write_region == 0x660040, "write_region moved")
ASSERT(xm1_image_input_read_region == 0x66026c, "read_region moved")
ASSERT(xm1_image_input_set_offset == 0x66032c, "set_offset moved")
ASSERT(xm1_image_input_reset == 0x66049c, "reset moved")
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
ASSERT(xm1_image_routes_disable == 0xef0874, "routes: disable moved")
ASSERT(xm1_image_routes_release_generator == 0xef0890, "routes: release_generator moved")
ASSERT(xm1_image_routes_start_generator == 0xef08f0, "routes: start_generator moved")
ASSERT(xm1_image_routes_stop_generator == 0xef0910, "routes: stop_generator moved")
ASSERT(xm1_image_routes_write_mode == 0xef0930, "routes: write_mode moved")
ASSERT(xm1_image_routes_write_period == 0xef09dc, "routes: write_period moved")
ASSERT(xm1_image_routes_write_next_period == 0xef0a44, "routes: write_next_period moved")
ASSERT(xm1_image_routes_open == 0xef0aac, "routes: open moved")
ASSERT(xm1_image_routes_write_register == 0xef0ba0, "routes: write_register moved")
ASSERT(xm1_image_routes_read_register == 0xef0cbc, "routes: read_register moved")
ASSERT(xm1_image_routes_send_list == 0xef0e20, "routes: send_list moved")
ASSERT(xm1_image_routes_cancel == 0xef0f8c, "routes: cancel moved")
ASSERT(xm1_image_routes_prepare_command == 0xef1014, "routes: prepare_command moved")
ASSERT(xm1_image_routes_send_prepared == 0xef10c0, "routes: send_prepared moved")
ASSERT(xm1_image_routes_finish == 0xef10f0, "routes: finish moved")
ASSERT(xm1_image_routes_plane_set == 0xef116c, "routes: plane_set moved")
ASSERT(xm1_image_routes_submit_planes == 0xef12ac, "routes: submit_planes moved")
ASSERT(xm1_image_routes_read_bit31 == 0xef1b3c, "routes: read_bit31 moved")
ASSERT(xm1_image_routes_configure_planes == 0xef1c44, "routes: configure_planes moved")
ASSERT(xm1_image_routes_write_routing == 0xef1cd8, "routes: write_routing moved")
ASSERT(xm1_image_routes_write_sync == 0xef1e68, "routes: write_sync moved")
ASSERT(xm1_image_routes_write_sensor_format == 0xef1f94, "routes: write_sensor_format moved")
ASSERT(xm1_image_routes_set_format_bit4 == 0xef20b4, "routes: set_format_bit4 moved")
ASSERT(xm1_image_routes_set_line_length == 0xef2114, "routes: set_line_length moved")
ASSERT(SIZEOF(.panics) == 0, "a panic path")
ASSERT(SIZEOF(.forbidden) == 0, "initialized writable data")
