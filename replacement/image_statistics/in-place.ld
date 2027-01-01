/* The statistics block over stock's bodies in `[0x676054, 0x67c3e0)`, each entry's body at its stock address, what they
   share behind six of them, their state in stock's `[0x956690, 0x9566ac)` and their telemetry at the
   end. The session stays in stock's record at `0x820f40`. */
ENTRY(xm1_image_statistics_start_up)

xm1_image_statistics_enter_critical = 0x7235d8;
xm1_image_statistics_leave_critical = 0x7236b0;
xm1_image_statistics_allocate_handle = 0x65722c;
xm1_image_statistics_attach_interrupt = 0x64e918;
xm1_image_statistics_detach_interrupt = 0x64eb20;

MEMORY
{
  START_UP (rx) : ORIGIN = 0x676054, LENGTH = 0x676104 - 0x676054
  ACQUIRE (rx) : ORIGIN = 0x676104, LENGTH = 0x676254 - 0x676104
  RELEASE (rx) : ORIGIN = 0x676254, LENGTH = 0x676344 - 0x676254
  STOP_ALL (rx) : ORIGIN = 0x676344, LENGTH = 0x67647c - 0x676344
  SWITCH_PARTS (rx) : ORIGIN = 0x67647c, LENGTH = 0x6768f8 - 0x67647c
  WRITE_SELECTORS (rx) : ORIGIN = 0x6768f8, LENGTH = 0x676c18 - 0x6768f8
  WRITE_FIRST_GRID (rx) : ORIGIN = 0x676c18, LENGTH = 0x677014 - 0x676c18
  READ_FIRST_GRID (rx) : ORIGIN = 0x677014, LENGTH = 0x6771b0 - 0x677014
  WRITE_FIRST_BANK (rx) : ORIGIN = 0x6771b0, LENGTH = 0x6774cc - 0x6771b0
  READ_FIRST_BANK (rx) : ORIGIN = 0x6774cc, LENGTH = 0x677698 - 0x6774cc
  WRITE_SCALING (rx) : ORIGIN = 0x677698, LENGTH = 0x6777a4 - 0x677698
  READ_SCALING (rx) : ORIGIN = 0x6777a4, LENGTH = 0x677888 - 0x6777a4
  WRITE_COLOUR_MATRIX (rx) : ORIGIN = 0x677888, LENGTH = 0x677b00 - 0x677888
  SHARED (rx) : ORIGIN = 0x677b00, LENGTH = 0x6783b0 - 0x677b00
  READ_COLOUR_MATRIX (rx) : ORIGIN = 0x6783b0, LENGTH = 0x678754 - 0x6783b0
  WRITE_WEIGHTS (rx) : ORIGIN = 0x678754, LENGTH = 0x6788e8 - 0x678754
  READ_WEIGHTS (rx) : ORIGIN = 0x6788e8, LENGTH = 0x6789b4 - 0x6788e8
  WRITE_SECOND_GRID (rx) : ORIGIN = 0x6789b4, LENGTH = 0x678dc4 - 0x6789b4
  READ_SECOND_GRID (rx) : ORIGIN = 0x678dc4, LENGTH = 0x678f60 - 0x678dc4
  WRITE_SECOND_BANK (rx) : ORIGIN = 0x678f60, LENGTH = 0x6792b4 - 0x678f60
  READ_SECOND_BANK (rx) : ORIGIN = 0x6792b4, LENGTH = 0x679490 - 0x6792b4
  WRITE_THIRD_GRID (rx) : ORIGIN = 0x679490, LENGTH = 0x6798a0 - 0x679490
  READ_THIRD_GRID (rx) : ORIGIN = 0x6798a0, LENGTH = 0x679a3c - 0x6798a0
  WRITE_POINT (rx) : ORIGIN = 0x679a3c, LENGTH = 0x679c60 - 0x679a3c
  WRITE_EXPOSURE_WINDOW (rx) : ORIGIN = 0x679c60, LENGTH = 0x679eac - 0x679c60
  READ_EXPOSURE_WINDOW (rx) : ORIGIN = 0x679eac, LENGTH = 0x679fb0 - 0x679eac
  WRITE_COLUMN_WINDOW (rx) : ORIGIN = 0x679fb0, LENGTH = 0x67a26c - 0x679fb0
  READ_COLUMN_WINDOW (rx) : ORIGIN = 0x67a26c, LENGTH = 0x67a384 - 0x67a26c
  WRITE_ROW_WINDOW (rx) : ORIGIN = 0x67a384, LENGTH = 0x67a640 - 0x67a384
  READ_ROW_WINDOW (rx) : ORIGIN = 0x67a640, LENGTH = 0x67a80c - 0x67a640
  WRITE_THRESHOLD_1 (rx) : ORIGIN = 0x67a80c, LENGTH = 0x67a930 - 0x67a80c
  WRITE_THRESHOLD_2 (rx) : ORIGIN = 0x67a930, LENGTH = 0x67aa54 - 0x67a930
  WRITE_THRESHOLD_3 (rx) : ORIGIN = 0x67aa54, LENGTH = 0x67ab78 - 0x67aa54
  WRITE_THRESHOLD_4 (rx) : ORIGIN = 0x67ab78, LENGTH = 0x67ac9c - 0x67ab78
  WRITE_THRESHOLD_5 (rx) : ORIGIN = 0x67ac9c, LENGTH = 0x67adc0 - 0x67ac9c
  WRITE_THRESHOLD_6 (rx) : ORIGIN = 0x67adc0, LENGTH = 0x67aee4 - 0x67adc0
  WRITE_THREE (rx) : ORIGIN = 0x67aee4, LENGTH = 0x67b08c - 0x67aee4
  WRITE_EXPOSURE_COUNT (rx) : ORIGIN = 0x67b08c, LENGTH = 0x67b194 - 0x67b08c
  WRITE_CONTRAST_WINDOW (rx) : ORIGIN = 0x67b194, LENGTH = 0x67b3ec - 0x67b194
  READ_CONTRAST_WINDOW (rx) : ORIGIN = 0x67b3ec, LENGTH = 0x67b510 - 0x67b3ec
  WRITE_CONTRAST_THRESHOLD (rx) : ORIGIN = 0x67b510, LENGTH = 0x67b634 - 0x67b510
  WRITE_CONTRAST_COUNT (rx) : ORIGIN = 0x67b634, LENGTH = 0x67b73c - 0x67b634
  OPEN_CHANNEL (rx) : ORIGIN = 0x67b73c, LENGTH = 0x67b800 - 0x67b73c
  CLOSE_CHANNEL (rx) : ORIGIN = 0x67b800, LENGTH = 0x67b878 - 0x67b800
  START_CHANNEL (rx) : ORIGIN = 0x67b878, LENGTH = 0x67ba44 - 0x67b878
  STOP_CHANNEL (rx) : ORIGIN = 0x67ba44, LENGTH = 0x67bfdc - 0x67ba44
  INTERRUPT (rx) : ORIGIN = 0x67bfdc, LENGTH = 0x67c3d4 - 0x67bfdc
  STATE (rw) : ORIGIN = 0x956690, LENGTH = 0x9566ac - 0x956690
  TELEMETRY (rwx) : ORIGIN = 0x67c3d4, LENGTH = 0x67c3e0 - 0x67c3d4
}

SECTIONS
{
  .panics : { *(.text.*panicking*) } > SHARED
  .start_up : { KEEP(*(.text.xm1_image_statistics_start_up)) } > START_UP
  .acquire : { KEEP(*(.text.xm1_image_statistics_acquire)) } > ACQUIRE
  .release : { KEEP(*(.text.xm1_image_statistics_release)) } > RELEASE
  .stop_all : { KEEP(*(.text.xm1_image_statistics_stop_all)) } > STOP_ALL
  .switch_parts : { KEEP(*(.text.xm1_image_statistics_switch_parts)) } > SWITCH_PARTS
  .write_selectors : { KEEP(*(.text.xm1_image_statistics_write_selectors)) } > WRITE_SELECTORS
  .write_first_grid : { KEEP(*(.text.xm1_image_statistics_write_first_grid)) } > WRITE_FIRST_GRID
  .read_first_grid : { KEEP(*(.text.xm1_image_statistics_read_first_grid)) } > READ_FIRST_GRID
  .write_first_bank : { KEEP(*(.text.xm1_image_statistics_write_first_bank)) } > WRITE_FIRST_BANK
  .read_first_bank : { KEEP(*(.text.xm1_image_statistics_read_first_bank)) } > READ_FIRST_BANK
  .write_scaling : { KEEP(*(.text.xm1_image_statistics_write_scaling)) } > WRITE_SCALING
  .read_scaling : { KEEP(*(.text.xm1_image_statistics_read_scaling)) } > READ_SCALING
  .write_colour_matrix : { KEEP(*(.text.xm1_image_statistics_write_colour_matrix)) } > WRITE_COLOUR_MATRIX
  .read_colour_matrix : { KEEP(*(.text.xm1_image_statistics_read_colour_matrix)) } > READ_COLOUR_MATRIX
  .write_weights : { KEEP(*(.text.xm1_image_statistics_write_weights)) } > WRITE_WEIGHTS
  .read_weights : { KEEP(*(.text.xm1_image_statistics_read_weights)) } > READ_WEIGHTS
  .write_second_grid : { KEEP(*(.text.xm1_image_statistics_write_second_grid)) } > WRITE_SECOND_GRID
  .read_second_grid : { KEEP(*(.text.xm1_image_statistics_read_second_grid)) } > READ_SECOND_GRID
  .write_second_bank : { KEEP(*(.text.xm1_image_statistics_write_second_bank)) } > WRITE_SECOND_BANK
  .read_second_bank : { KEEP(*(.text.xm1_image_statistics_read_second_bank)) } > READ_SECOND_BANK
  .write_third_grid : { KEEP(*(.text.xm1_image_statistics_write_third_grid)) } > WRITE_THIRD_GRID
  .read_third_grid : { KEEP(*(.text.xm1_image_statistics_read_third_grid)) } > READ_THIRD_GRID
  .write_point : { KEEP(*(.text.xm1_image_statistics_write_point)) } > WRITE_POINT
  .write_exposure_window : { KEEP(*(.text.xm1_image_statistics_write_exposure_window)) } > WRITE_EXPOSURE_WINDOW
  .read_exposure_window : { KEEP(*(.text.xm1_image_statistics_read_exposure_window)) } > READ_EXPOSURE_WINDOW
  .write_column_window : { KEEP(*(.text.xm1_image_statistics_write_column_window)) } > WRITE_COLUMN_WINDOW
  .read_column_window : { KEEP(*(.text.xm1_image_statistics_read_column_window)) } > READ_COLUMN_WINDOW
  .write_row_window : { KEEP(*(.text.xm1_image_statistics_write_row_window)) } > WRITE_ROW_WINDOW
  .read_row_window : { KEEP(*(.text.xm1_image_statistics_read_row_window)) } > READ_ROW_WINDOW
  .write_threshold_1 : { KEEP(*(.text.xm1_image_statistics_write_threshold_1)) } > WRITE_THRESHOLD_1
  .write_threshold_2 : { KEEP(*(.text.xm1_image_statistics_write_threshold_2)) } > WRITE_THRESHOLD_2
  .write_threshold_3 : { KEEP(*(.text.xm1_image_statistics_write_threshold_3)) } > WRITE_THRESHOLD_3
  .write_threshold_4 : { KEEP(*(.text.xm1_image_statistics_write_threshold_4)) } > WRITE_THRESHOLD_4
  .write_threshold_5 : { KEEP(*(.text.xm1_image_statistics_write_threshold_5)) } > WRITE_THRESHOLD_5
  .write_threshold_6 : { KEEP(*(.text.xm1_image_statistics_write_threshold_6)) } > WRITE_THRESHOLD_6
  .write_three : { KEEP(*(.text.xm1_image_statistics_write_three)) } > WRITE_THREE
  .write_exposure_count : { KEEP(*(.text.xm1_image_statistics_write_exposure_count)) } > WRITE_EXPOSURE_COUNT
  .write_contrast_window : { KEEP(*(.text.xm1_image_statistics_write_contrast_window)) } > WRITE_CONTRAST_WINDOW
  .read_contrast_window : { KEEP(*(.text.xm1_image_statistics_read_contrast_window)) } > READ_CONTRAST_WINDOW
  .write_contrast_threshold : { KEEP(*(.text.xm1_image_statistics_write_contrast_threshold)) } > WRITE_CONTRAST_THRESHOLD
  .write_contrast_count : { KEEP(*(.text.xm1_image_statistics_write_contrast_count)) } > WRITE_CONTRAST_COUNT
  .open_channel : { KEEP(*(.text.xm1_image_statistics_open_channel)) } > OPEN_CHANNEL
  .close_channel : { KEEP(*(.text.xm1_image_statistics_close_channel)) } > CLOSE_CHANNEL
  .start_channel : { KEEP(*(.text.xm1_image_statistics_start_channel)) } > START_CHANNEL
  .stop_channel : { KEEP(*(.text.xm1_image_statistics_stop_channel)) } > STOP_CHANNEL
  .interrupt : { KEEP(*(.text.xm1_image_statistics_interrupt)) } > INTERRUPT
  .grids : { *(.text.*10write_grid*) *(.text.*4auto*) } > WRITE_FIRST_GRID
  .windows : { *(.text.*12write_window*) } > WRITE_SECOND_GRID
  .channel_stop_all : { *(.text.*8channels8stop_all*) } > READ_COLOUR_MATRIX
  .channel_start : { *(.text.*8channels5start*) } > WRITE_SECOND_BANK
  .channels : { *(.text.*8channels*) } > WRITE_THIRD_GRID
  .shared : { *(.text .text.* .rodata .rodata.*) } > SHARED
  .state (NOLOAD) : { *(.bss.state) } > STATE
  .telemetry : { *(.data.telemetry) } > TELEMETRY
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > SHARED
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(xm1_image_statistics_start_up == 0x676054, "start_up moved")
ASSERT(xm1_image_statistics_acquire == 0x676104, "acquire moved")
ASSERT(xm1_image_statistics_release == 0x676254, "release moved")
ASSERT(xm1_image_statistics_stop_all == 0x676344, "stop_all moved")
ASSERT(xm1_image_statistics_switch_parts == 0x67647c, "switch_parts moved")
ASSERT(xm1_image_statistics_write_selectors == 0x6768f8, "write_selectors moved")
ASSERT(xm1_image_statistics_write_first_grid == 0x676c18, "write_first_grid moved")
ASSERT(xm1_image_statistics_read_first_grid == 0x677014, "read_first_grid moved")
ASSERT(xm1_image_statistics_write_first_bank == 0x6771b0, "write_first_bank moved")
ASSERT(xm1_image_statistics_read_first_bank == 0x6774cc, "read_first_bank moved")
ASSERT(xm1_image_statistics_write_scaling == 0x677698, "write_scaling moved")
ASSERT(xm1_image_statistics_read_scaling == 0x6777a4, "read_scaling moved")
ASSERT(xm1_image_statistics_write_colour_matrix == 0x677888, "write_colour_matrix moved")
ASSERT(xm1_image_statistics_read_colour_matrix == 0x6783b0, "read_colour_matrix moved")
ASSERT(xm1_image_statistics_write_weights == 0x678754, "write_weights moved")
ASSERT(xm1_image_statistics_read_weights == 0x6788e8, "read_weights moved")
ASSERT(xm1_image_statistics_write_second_grid == 0x6789b4, "write_second_grid moved")
ASSERT(xm1_image_statistics_read_second_grid == 0x678dc4, "read_second_grid moved")
ASSERT(xm1_image_statistics_write_second_bank == 0x678f60, "write_second_bank moved")
ASSERT(xm1_image_statistics_read_second_bank == 0x6792b4, "read_second_bank moved")
ASSERT(xm1_image_statistics_write_third_grid == 0x679490, "write_third_grid moved")
ASSERT(xm1_image_statistics_read_third_grid == 0x6798a0, "read_third_grid moved")
ASSERT(xm1_image_statistics_write_point == 0x679a3c, "write_point moved")
ASSERT(xm1_image_statistics_write_exposure_window == 0x679c60, "write_exposure_window moved")
ASSERT(xm1_image_statistics_read_exposure_window == 0x679eac, "read_exposure_window moved")
ASSERT(xm1_image_statistics_write_column_window == 0x679fb0, "write_column_window moved")
ASSERT(xm1_image_statistics_read_column_window == 0x67a26c, "read_column_window moved")
ASSERT(xm1_image_statistics_write_row_window == 0x67a384, "write_row_window moved")
ASSERT(xm1_image_statistics_read_row_window == 0x67a640, "read_row_window moved")
ASSERT(xm1_image_statistics_write_threshold_1 == 0x67a80c, "write_threshold_1 moved")
ASSERT(xm1_image_statistics_write_threshold_2 == 0x67a930, "write_threshold_2 moved")
ASSERT(xm1_image_statistics_write_threshold_3 == 0x67aa54, "write_threshold_3 moved")
ASSERT(xm1_image_statistics_write_threshold_4 == 0x67ab78, "write_threshold_4 moved")
ASSERT(xm1_image_statistics_write_threshold_5 == 0x67ac9c, "write_threshold_5 moved")
ASSERT(xm1_image_statistics_write_threshold_6 == 0x67adc0, "write_threshold_6 moved")
ASSERT(xm1_image_statistics_write_three == 0x67aee4, "write_three moved")
ASSERT(xm1_image_statistics_write_exposure_count == 0x67b08c, "write_exposure_count moved")
ASSERT(xm1_image_statistics_write_contrast_window == 0x67b194, "write_contrast_window moved")
ASSERT(xm1_image_statistics_read_contrast_window == 0x67b3ec, "read_contrast_window moved")
ASSERT(xm1_image_statistics_write_contrast_threshold == 0x67b510, "write_contrast_threshold moved")
ASSERT(xm1_image_statistics_write_contrast_count == 0x67b634, "write_contrast_count moved")
ASSERT(xm1_image_statistics_open_channel == 0x67b73c, "open_channel moved")
ASSERT(xm1_image_statistics_close_channel == 0x67b800, "close_channel moved")
ASSERT(xm1_image_statistics_start_channel == 0x67b878, "start_channel moved")
ASSERT(xm1_image_statistics_stop_channel == 0x67ba44, "stop_channel moved")
ASSERT(xm1_image_statistics_interrupt == 0x67bfdc, "interrupt moved")
ASSERT(SIZEOF(.panics) == 0, "a panic path")
ASSERT(SIZEOF(.forbidden) == 0, "initialized writable data")
