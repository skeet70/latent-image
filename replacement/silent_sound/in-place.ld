/* The answers over stock's sound code, `[0x6e4a7c, 0x6ea4cc)` and `[0x6ea514, 0x6ed350)` without the two spans of
   `key_sounds`, each at its stock address, and one word in stock's stream state. */
ENTRY(xm1_silent_release)

MEMORY
{
  CODE (rx) : ORIGIN = 0x6e4ab4, LENGTH = 0x6ed350 - 0x6e4ab4
  STATE (rw) : ORIGIN = 0x9566b0, LENGTH = 0x956750 - 0x9566b0
}

SECTIONS
{
  .release 0x6e4ab4 : { KEEP(*(.text.xm1_silent_release)) } > CODE
  .change_output 0x6e4bb8 : { KEEP(*(.text.xm1_silent_change_output)) } > CODE
  .change_power 0x6e4be4 : { KEEP(*(.text.xm1_silent_change_power)) } > CODE
  .set_zoom 0x6e4c10 : { KEEP(*(.text.xm1_silent_set_zoom)) } > CODE
  .nothing_display 0x6e4c64 : { KEEP(*(.text.xm1_silent_nothing_display)) } > CODE
  .nothing_panel 0x6e4c84 : { KEEP(*(.text.xm1_silent_nothing_panel)) } > CODE
  .nothing_link 0x6e4c94 : { KEEP(*(.text.xm1_silent_nothing_link)) } > CODE
  .nothing_mode 0x6e4cc8 : { KEEP(*(.text.xm1_silent_nothing_mode)) } > CODE
  .nothing_release 0x6e5094 : { KEEP(*(.text.xm1_silent_nothing_release)) } > CODE
  .start 0x6e6210 : { KEEP(*(.text.xm1_silent_start)) } > CODE
  .write_converter 0x6e7858 : { KEEP(*(.text.xm1_silent_write_converter)) } > CODE
  .complete 0x6eb0f4 : { KEEP(*(.text.xm1_silent_complete)) } > CODE
  .stream_format 0x6ec520 : { KEEP(*(.text.xm1_silent_stream_format)) } > CODE
  .stream_levels 0x6ec538 : { KEEP(*(.text.xm1_silent_stream_levels)) } > CODE
  .stream_channels 0x6ec554 : { KEEP(*(.text.xm1_silent_stream_channels)) } > CODE
  .stream_begin 0x6ec570 : { KEEP(*(.text.xm1_silent_stream_begin)) } > CODE
  .stream_stop 0x6ec630 : { KEEP(*(.text.xm1_silent_stream_stop)) } > CODE
  .stream_output 0x6ec694 : { KEEP(*(.text.xm1_silent_stream_output)) } > CODE
  .stream_mark 0x6ec6c8 : { KEEP(*(.text.xm1_silent_stream_mark)) } > CODE
  .ignore_end 0x6ecedc : { KEEP(*(.text.xm1_silent_ignore_end)) } > CODE
  .queue_start 0x6ed00c : { KEEP(*(.text.xm1_silent_queue_start)) } > CODE
  .play_clip 0x6ed0d8 : { KEEP(*(.text.xm1_silent_play_clip)) } > CODE
  .play_track 0x6ed150 : { KEEP(*(.text.xm1_silent_play_track)) } > CODE
  .end_track 0x6ed208 : { KEEP(*(.text.xm1_silent_end_track)) } > CODE
  .shared : { *(.text .text.* .rodata .rodata.*) } > CODE
  .state (NOLOAD) : { *(.bss.*STATE*) } > STATE
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > CODE
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(xm1_silent_release == 0x6e4ab4, "release moved")
ASSERT(xm1_silent_change_output == 0x6e4bb8, "change_output moved")
ASSERT(xm1_silent_change_power == 0x6e4be4, "change_power moved")
ASSERT(xm1_silent_set_zoom == 0x6e4c10, "set_zoom moved")
ASSERT(xm1_silent_nothing_display == 0x6e4c64, "nothing_display moved")
ASSERT(xm1_silent_nothing_panel == 0x6e4c84, "nothing_panel moved")
ASSERT(xm1_silent_nothing_link == 0x6e4c94, "nothing_link moved")
ASSERT(xm1_silent_nothing_mode == 0x6e4cc8, "nothing_mode moved")
ASSERT(xm1_silent_nothing_release == 0x6e5094, "nothing_release moved")
ASSERT(xm1_silent_start == 0x6e6210, "start moved")
ASSERT(xm1_silent_write_converter == 0x6e7858, "write_converter moved")
ASSERT(xm1_silent_complete == 0x6eb0f4, "complete moved")
ASSERT(xm1_silent_stream_format == 0x6ec520, "stream_format moved")
ASSERT(xm1_silent_stream_levels == 0x6ec538, "stream_levels moved")
ASSERT(xm1_silent_stream_channels == 0x6ec554, "stream_channels moved")
ASSERT(xm1_silent_stream_begin == 0x6ec570, "stream_begin moved")
ASSERT(xm1_silent_stream_stop == 0x6ec630, "stream_stop moved")
ASSERT(xm1_silent_stream_output == 0x6ec694, "stream_output moved")
ASSERT(xm1_silent_stream_mark == 0x6ec6c8, "stream_mark moved")
ASSERT(xm1_silent_ignore_end == 0x6ecedc, "ignore_end moved")
ASSERT(xm1_silent_queue_start == 0x6ed00c, "queue_start moved")
ASSERT(xm1_silent_play_clip == 0x6ed0d8, "play_clip moved")
ASSERT(xm1_silent_play_track == 0x6ed150, "play_track moved")
ASSERT(xm1_silent_end_track == 0x6ed208, "end_track moved")
ASSERT(SIZEOF(.forbidden) == 0, "initialized or unplaced writable data")
