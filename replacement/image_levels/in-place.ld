/* The level block over stock's bodies in `[0x684eb4, 0x688e7c)`, each entry's body at its stock address, what they share
   behind the curves', and their telemetry at the end. The session stays in stock's record at `0x820f88`. */
ENTRY(xm1_image_levels_acquire)

xm1_image_levels_enter_critical = 0x7235d8;
xm1_image_levels_leave_critical = 0x7236b0;

MEMORY
{
  ACQUIRE (rx) : ORIGIN = 0x684eb4, LENGTH = 0x685004 - 0x684eb4
  RELEASE (rx) : ORIGIN = 0x685004, LENGTH = 0x685100 - 0x685004
  RESET (rx) : ORIGIN = 0x685100, LENGTH = 0x685208 - 0x685100
  WRITE_FIRST_STAGE (rx) : ORIGIN = 0x685208, LENGTH = 0x6852ec - 0x685208
  WRITE_SECOND_STAGE (rx) : ORIGIN = 0x6852ec, LENGTH = 0x6853d0 - 0x6852ec
  WRITE_THIRD_STAGE (rx) : ORIGIN = 0x6853d0, LENGTH = 0x6854b4 - 0x6853d0
  WRITE_FOURTH_STAGE (rx) : ORIGIN = 0x6854b4, LENGTH = 0x685598 - 0x6854b4
  WRITE_GATES (rx) : ORIGIN = 0x685598, LENGTH = 0x6856cc - 0x685598
  READ_GATES (rx) : ORIGIN = 0x6856cc, LENGTH = 0x68577c - 0x6856cc
  WRITE_PATH (rx) : ORIGIN = 0x68577c, LENGTH = 0x6858e0 - 0x68577c
  READ_PATH (rx) : ORIGIN = 0x6858e0, LENGTH = 0x685a84 - 0x6858e0
  WRITE_GRADE (rx) : ORIGIN = 0x685a84, LENGTH = 0x685b94 - 0x685a84
  WRITE_ORIGIN (rx) : ORIGIN = 0x685b94, LENGTH = 0x685dd0 - 0x685b94
  WRITE_FORMAT (rx) : ORIGIN = 0x685dd0, LENGTH = 0x68604c - 0x685dd0
  WRITE_EXTENT (rx) : ORIGIN = 0x68604c, LENGTH = 0x686308 - 0x68604c
  WRITE_DIVISION (rx) : ORIGIN = 0x686308, LENGTH = 0x686560 - 0x686308
  WRITE_GATE (rx) : ORIGIN = 0x686560, LENGTH = 0x68661c - 0x686560
  READ_GATE (rx) : ORIGIN = 0x68661c, LENGTH = 0x6866d4 - 0x68661c
  WRITE_POINTS (rx) : ORIGIN = 0x6866d4, LENGTH = 0x686904 - 0x6866d4
  WRITE_PAIRS (rx) : ORIGIN = 0x686904, LENGTH = 0x686b54 - 0x686904
  WRITE_AREA (rx) : ORIGIN = 0x686b54, LENGTH = 0x686e10 - 0x686b54
  WRITE_BLOCK (rx) : ORIGIN = 0x686e10, LENGTH = 0x6873b8 - 0x686e10
  WRITE_OUTPUT (rx) : ORIGIN = 0x6873b8, LENGTH = 0x687474 - 0x6873b8
  READ_OUTPUT (rx) : ORIGIN = 0x687474, LENGTH = 0x68752c - 0x687474
  WRITE_WINDOW (rx) : ORIGIN = 0x68752c, LENGTH = 0x6879a8 - 0x68752c
  LOAD_CURVES (rx) : ORIGIN = 0x6879a8, LENGTH = 0x687ef0 - 0x6879a8
  WRITE_MODE (rx) : ORIGIN = 0x687ef0, LENGTH = 0x687fc8 - 0x687ef0
  READ_MODE (rx) : ORIGIN = 0x687fc8, LENGTH = 0x688098 - 0x687fc8
  WRITE_SECOND_WINDOW (rx) : ORIGIN = 0x688098, LENGTH = 0x6882f4 - 0x688098
  WRITE_SECOND_EXTENT (rx) : ORIGIN = 0x6882f4, LENGTH = 0x688730 - 0x6882f4
  LOAD_ROTATED (rx) : ORIGIN = 0x688730, LENGTH = 0x6889f0 - 0x688730
  LOAD_FIRST_TABLES (rx) : ORIGIN = 0x6889f0, LENGTH = 0x688c44 - 0x6889f0
  LOAD_SECOND_TABLES (rx) : ORIGIN = 0x688c44, LENGTH = 0x688e70 - 0x688c44
  TELEMETRY (rwx) : ORIGIN = 0x688e70, LENGTH = 0x688e7c - 0x688e70
}

SECTIONS
{
  .panics : { *(.text.*panicking*) } > LOAD_CURVES
  .acquire : { KEEP(*(.text.xm1_image_levels_acquire)) } > ACQUIRE
  .release : { KEEP(*(.text.xm1_image_levels_release)) } > RELEASE
  .reset : { KEEP(*(.text.xm1_image_levels_reset)) } > RESET
  .write_first_stage : { KEEP(*(.text.xm1_image_levels_write_first_stage)) } > WRITE_FIRST_STAGE
  .write_second_stage : { KEEP(*(.text.xm1_image_levels_write_second_stage)) } > WRITE_SECOND_STAGE
  .write_third_stage : { KEEP(*(.text.xm1_image_levels_write_third_stage)) } > WRITE_THIRD_STAGE
  .write_fourth_stage : { KEEP(*(.text.xm1_image_levels_write_fourth_stage)) } > WRITE_FOURTH_STAGE
  .write_gates : { KEEP(*(.text.xm1_image_levels_write_gates)) } > WRITE_GATES
  .read_gates : { KEEP(*(.text.xm1_image_levels_read_gates)) } > READ_GATES
  .write_path : { KEEP(*(.text.xm1_image_levels_write_path)) } > WRITE_PATH
  .read_path : { KEEP(*(.text.xm1_image_levels_read_path)) } > READ_PATH
  .write_grade : { KEEP(*(.text.xm1_image_levels_write_grade)) } > WRITE_GRADE
  .write_origin : { KEEP(*(.text.xm1_image_levels_write_origin)) } > WRITE_ORIGIN
  .write_format : { KEEP(*(.text.xm1_image_levels_write_format)) } > WRITE_FORMAT
  .write_extent : { KEEP(*(.text.xm1_image_levels_write_extent)) } > WRITE_EXTENT
  .write_division : { KEEP(*(.text.xm1_image_levels_write_division)) } > WRITE_DIVISION
  .write_gate : { KEEP(*(.text.xm1_image_levels_write_gate)) } > WRITE_GATE
  .read_gate : { KEEP(*(.text.xm1_image_levels_read_gate)) } > READ_GATE
  .write_points : { KEEP(*(.text.xm1_image_levels_write_points)) } > WRITE_POINTS
  .write_pairs : { KEEP(*(.text.xm1_image_levels_write_pairs)) } > WRITE_PAIRS
  .write_area : { KEEP(*(.text.xm1_image_levels_write_area)) } > WRITE_AREA
  .write_block : { KEEP(*(.text.xm1_image_levels_write_block)) } > WRITE_BLOCK
  .write_output : { KEEP(*(.text.xm1_image_levels_write_output)) } > WRITE_OUTPUT
  .read_output : { KEEP(*(.text.xm1_image_levels_read_output)) } > READ_OUTPUT
  .write_window : { KEEP(*(.text.xm1_image_levels_write_window)) } > WRITE_WINDOW
  .load_curves : { KEEP(*(.text.xm1_image_levels_load_curves)) } > LOAD_CURVES
  .write_mode : { KEEP(*(.text.xm1_image_levels_write_mode)) } > WRITE_MODE
  .read_mode : { KEEP(*(.text.xm1_image_levels_read_mode)) } > READ_MODE
  .write_second_window : { KEEP(*(.text.xm1_image_levels_write_second_window)) } > WRITE_SECOND_WINDOW
  .write_second_extent : { KEEP(*(.text.xm1_image_levels_write_second_extent)) } > WRITE_SECOND_EXTENT
  .load_rotated : { KEEP(*(.text.xm1_image_levels_load_rotated)) } > LOAD_ROTATED
  .load_first_tables : { KEEP(*(.text.xm1_image_levels_load_first_tables)) } > LOAD_FIRST_TABLES
  .load_second_tables : { KEEP(*(.text.xm1_image_levels_load_second_tables)) } > LOAD_SECOND_TABLES
  .shared : { *(.text .text.* .rodata .rodata.*) } > LOAD_CURVES
  .telemetry : { *(.data.telemetry) } > TELEMETRY
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > LOAD_CURVES
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(xm1_image_levels_acquire == 0x684eb4, "acquire moved")
ASSERT(xm1_image_levels_release == 0x685004, "release moved")
ASSERT(xm1_image_levels_reset == 0x685100, "reset moved")
ASSERT(xm1_image_levels_write_first_stage == 0x685208, "write_first_stage moved")
ASSERT(xm1_image_levels_write_second_stage == 0x6852ec, "write_second_stage moved")
ASSERT(xm1_image_levels_write_third_stage == 0x6853d0, "write_third_stage moved")
ASSERT(xm1_image_levels_write_fourth_stage == 0x6854b4, "write_fourth_stage moved")
ASSERT(xm1_image_levels_write_gates == 0x685598, "write_gates moved")
ASSERT(xm1_image_levels_read_gates == 0x6856cc, "read_gates moved")
ASSERT(xm1_image_levels_write_path == 0x68577c, "write_path moved")
ASSERT(xm1_image_levels_read_path == 0x6858e0, "read_path moved")
ASSERT(xm1_image_levels_write_grade == 0x685a84, "write_grade moved")
ASSERT(xm1_image_levels_write_origin == 0x685b94, "write_origin moved")
ASSERT(xm1_image_levels_write_format == 0x685dd0, "write_format moved")
ASSERT(xm1_image_levels_write_extent == 0x68604c, "write_extent moved")
ASSERT(xm1_image_levels_write_division == 0x686308, "write_division moved")
ASSERT(xm1_image_levels_write_gate == 0x686560, "write_gate moved")
ASSERT(xm1_image_levels_read_gate == 0x68661c, "read_gate moved")
ASSERT(xm1_image_levels_write_points == 0x6866d4, "write_points moved")
ASSERT(xm1_image_levels_write_pairs == 0x686904, "write_pairs moved")
ASSERT(xm1_image_levels_write_area == 0x686b54, "write_area moved")
ASSERT(xm1_image_levels_write_block == 0x686e10, "write_block moved")
ASSERT(xm1_image_levels_write_output == 0x6873b8, "write_output moved")
ASSERT(xm1_image_levels_read_output == 0x687474, "read_output moved")
ASSERT(xm1_image_levels_write_window == 0x68752c, "write_window moved")
ASSERT(xm1_image_levels_load_curves == 0x6879a8, "load_curves moved")
ASSERT(xm1_image_levels_write_mode == 0x687ef0, "write_mode moved")
ASSERT(xm1_image_levels_read_mode == 0x687fc8, "read_mode moved")
ASSERT(xm1_image_levels_write_second_window == 0x688098, "write_second_window moved")
ASSERT(xm1_image_levels_write_second_extent == 0x6882f4, "write_second_extent moved")
ASSERT(xm1_image_levels_load_rotated == 0x688730, "load_rotated moved")
ASSERT(xm1_image_levels_load_first_tables == 0x6889f0, "load_first_tables moved")
ASSERT(xm1_image_levels_load_second_tables == 0x688c44, "load_second_tables moved")
ASSERT(SIZEOF(.panics) == 0, "a panic path")
ASSERT(SIZEOF(.forbidden) == 0, "initialized writable data")
