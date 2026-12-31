/* Development's register drivers over stock's bodies in `[0x6748a8, 0x67566c)`, `[0x6757c8, 0x675ff8)`,
   `[0x688f58, 0x68b674)`, `[0x68b750, 0x68bf44)`, `[0x68ecf8, 0x68edb0)` and `[0x68f5b0, 0x68f668)`: each entry at its stock
   address, the rest and the counter behind `set_lookup`. */
ENTRY(xm1_development_drivers_mode)

MEMORY
{
  MODE (rx) : ORIGIN = 0x6748a8, LENGTH = 0x674978 - 0x6748a8
  OFFSETS (rx) : ORIGIN = 0x674978, LENGTH = 0x674a4c - 0x674978
  BOUNDS (rx) : ORIGIN = 0x674a4c, LENGTH = 0x674d8c - 0x674a4c
  PLANES (rx) : ORIGIN = 0x674d8c, LENGTH = 0x6750c4 - 0x674d8c
  COLOURS (rx) : ORIGIN = 0x6750c4, LENGTH = 0x67566c - 0x6750c4
  TABLES (rx) : ORIGIN = 0x6757c8, LENGTH = 0x675cbc - 0x6757c8
  EXTRA (rx) : ORIGIN = 0x675cbc, LENGTH = 0x675cf0 - 0x675cbc
  PADDING (rx) : ORIGIN = 0x675cf0, LENGTH = 0x675ff8 - 0x675cf0
  PRIMARY (rx) : ORIGIN = 0x688f58, LENGTH = 0x688ff0 - 0x688f58
  FIFTH (rx) : ORIGIN = 0x688ff0, LENGTH = 0x689048 - 0x688ff0
  FOURTH (rx) : ORIGIN = 0x689048, LENGTH = 0x6890a0 - 0x689048
  THIRD (rx) : ORIGIN = 0x6890a0, LENGTH = 0x6890f8 - 0x6890a0
  SECOND (rx) : ORIGIN = 0x6890f8, LENGTH = 0x689150 - 0x6890f8
  LOOKUP (rx) : ORIGIN = 0x689150, LENGTH = 0x6891c8 - 0x689150
  LARGE (rx) : ORIGIN = 0x6891c8, LENGTH = 0x689240 - 0x6891c8
  ROUTING (rx) : ORIGIN = 0x689240, LENGTH = 0x689298 - 0x689240
  RUNTIME_FIRST (rx) : ORIGIN = 0x68b750, LENGTH = 0x68b7a8 - 0x68b750
  RUNTIME_SECOND (rx) : ORIGIN = 0x68b7a8, LENGTH = 0x68b800 - 0x68b7a8
  RUNTIME_THIRD (rx) : ORIGIN = 0x68b800, LENGTH = 0x68b858 - 0x68b800
  SET_FIRST (rx) : ORIGIN = 0x68b858, LENGTH = 0x68bab0 - 0x68b858
  SET_SECOND (rx) : ORIGIN = 0x68bab0, LENGTH = 0x68bd4c - 0x68bab0
  SET_THIRD (rx) : ORIGIN = 0x68bd4c, LENGTH = 0x68be84 - 0x68bd4c
  COMMIT (rx) : ORIGIN = 0x68be84, LENGTH = 0x68bf44 - 0x68be84
  SET_PRIMARY (rx) : ORIGIN = 0x689298, LENGTH = 0x6893f4 - 0x689298
  SET_SECOND_FILTER (rx) : ORIGIN = 0x6893f4, LENGTH = 0x68949c - 0x6893f4
  SET_THIRD_FILTER (rx) : ORIGIN = 0x68949c, LENGTH = 0x689604 - 0x68949c
  SET_FOURTH_FILTER (rx) : ORIGIN = 0x689604, LENGTH = 0x6899fc - 0x689604
  SET_FIFTH_FILTER (rx) : ORIGIN = 0x6899fc, LENGTH = 0x689fe8 - 0x6899fc
  SET_LOOKUP (rx) : ORIGIN = 0x689fe8, LENGTH = 0x68a400 - 0x689fe8
  SET_LARGE (rx) : ORIGIN = 0x68ae24, LENGTH = 0x68b200 - 0x68ae24
  SECOND_CENTRE (rx) : ORIGIN = 0x68ecf8, LENGTH = 0x68edb0 - 0x68ecf8
  CENTRE (rx) : ORIGIN = 0x68f5b0, LENGTH = 0x68f668 - 0x68f5b0
  REST (rx) : ORIGIN = 0x68a400, LENGTH = 0x68ae20 - 0x68a400
  REFUSED (rwx) : ORIGIN = 0x68ae20, LENGTH = 4
}

SECTIONS
{
  .panics : { *(.text.*panicking*) } > REST
  .mode : { KEEP(*(.text.xm1_development_drivers_mode)) } > MODE
  .offsets : { KEEP(*(.text.xm1_development_drivers_offsets)) } > OFFSETS
  .bounds : { KEEP(*(.text.xm1_development_drivers_bounds)) } > BOUNDS
  .planes : { KEEP(*(.text.xm1_development_drivers_planes)) } > PLANES
  .colours : { KEEP(*(.text.xm1_development_drivers_colours)) } > COLOURS
  .tables : { KEEP(*(.text.xm1_development_drivers_tables)) } > TABLES
  .extra : { KEEP(*(.text.xm1_development_drivers_extra)) } > EXTRA
  .padding : { KEEP(*(.text.xm1_development_drivers_padding)) } > PADDING
  .primary : { KEEP(*(.text.xm1_development_drivers_primary)) } > PRIMARY
  .fifth : { KEEP(*(.text.xm1_development_drivers_fifth)) } > FIFTH
  .fourth : { KEEP(*(.text.xm1_development_drivers_fourth)) } > FOURTH
  .third : { KEEP(*(.text.xm1_development_drivers_third)) } > THIRD
  .second : { KEEP(*(.text.xm1_development_drivers_second)) } > SECOND
  .lookup : { KEEP(*(.text.xm1_development_drivers_lookup)) } > LOOKUP
  .large : { KEEP(*(.text.xm1_development_drivers_large)) } > LARGE
  .routing : { KEEP(*(.text.xm1_development_drivers_routing)) } > ROUTING
  .runtime_first : { KEEP(*(.text.xm1_development_drivers_runtime_first)) } > RUNTIME_FIRST
  .runtime_second : { KEEP(*(.text.xm1_development_drivers_runtime_second)) } > RUNTIME_SECOND
  .runtime_third : { KEEP(*(.text.xm1_development_drivers_runtime_third)) } > RUNTIME_THIRD
  .set_first : { KEEP(*(.text.xm1_development_drivers_set_first)) } > SET_FIRST
  .set_second : { KEEP(*(.text.xm1_development_drivers_set_second)) } > SET_SECOND
  .set_third : { KEEP(*(.text.xm1_development_drivers_set_third)) } > SET_THIRD
  .commit : { KEEP(*(.text.xm1_development_drivers_commit)) } > COMMIT
  .set_primary : { KEEP(*(.text.xm1_development_drivers_set_primary)) } > SET_PRIMARY
  .set_second_filter : { KEEP(*(.text.xm1_development_drivers_set_second_filter)) } > SET_SECOND_FILTER
  .set_third_filter : { KEEP(*(.text.xm1_development_drivers_set_third_filter)) } > SET_THIRD_FILTER
  .set_fourth_filter : { KEEP(*(.text.xm1_development_drivers_set_fourth_filter)) } > SET_FOURTH_FILTER
  .set_fifth_filter : { KEEP(*(.text.xm1_development_drivers_set_fifth_filter)) } > SET_FIFTH_FILTER
  .set_lookup : { KEEP(*(.text.xm1_development_drivers_set_lookup)) } > SET_LOOKUP
  .set_large : { KEEP(*(.text.xm1_development_drivers_set_large)) } > SET_LARGE
  .second_centre : { KEEP(*(.text.xm1_development_drivers_second_centre)) } > SECOND_CENTRE
  .centre : { KEEP(*(.text.xm1_development_drivers_centre)) } > CENTRE
  .refused : { *(.data.refused) } > REFUSED
  .rest : { *(.text .text.* .rodata .rodata.*) } > REST
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > REFUSED
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(xm1_development_drivers_mode == 0x6748a8, "mode moved")
ASSERT(xm1_development_drivers_offsets == 0x674978, "offsets moved")
ASSERT(xm1_development_drivers_bounds == 0x674a4c, "bounds moved")
ASSERT(xm1_development_drivers_planes == 0x674d8c, "planes moved")
ASSERT(xm1_development_drivers_colours == 0x6750c4, "colours moved")
ASSERT(xm1_development_drivers_tables == 0x6757c8, "tables moved")
ASSERT(xm1_development_drivers_extra == 0x675cbc, "extra moved")
ASSERT(xm1_development_drivers_padding == 0x675cf0, "padding moved")
ASSERT(xm1_development_drivers_primary == 0x688f58, "primary moved")
ASSERT(xm1_development_drivers_fifth == 0x688ff0, "fifth moved")
ASSERT(xm1_development_drivers_fourth == 0x689048, "fourth moved")
ASSERT(xm1_development_drivers_third == 0x6890a0, "third moved")
ASSERT(xm1_development_drivers_second == 0x6890f8, "second moved")
ASSERT(xm1_development_drivers_lookup == 0x689150, "lookup moved")
ASSERT(xm1_development_drivers_large == 0x6891c8, "large moved")
ASSERT(xm1_development_drivers_routing == 0x689240, "routing moved")
ASSERT(xm1_development_drivers_runtime_first == 0x68b750, "runtime_first moved")
ASSERT(xm1_development_drivers_runtime_second == 0x68b7a8, "runtime_second moved")
ASSERT(xm1_development_drivers_runtime_third == 0x68b800, "runtime_third moved")
ASSERT(xm1_development_drivers_set_first == 0x68b858, "set_first moved")
ASSERT(xm1_development_drivers_set_second == 0x68bab0, "set_second moved")
ASSERT(xm1_development_drivers_set_third == 0x68bd4c, "set_third moved")
ASSERT(xm1_development_drivers_commit == 0x68be84, "commit moved")
ASSERT(xm1_development_drivers_set_primary == 0x689298, "set_primary moved")
ASSERT(xm1_development_drivers_set_second_filter == 0x6893f4, "set_second_filter moved")
ASSERT(xm1_development_drivers_set_third_filter == 0x68949c, "set_third_filter moved")
ASSERT(xm1_development_drivers_set_fourth_filter == 0x689604, "set_fourth_filter moved")
ASSERT(xm1_development_drivers_set_fifth_filter == 0x6899fc, "set_fifth_filter moved")
ASSERT(xm1_development_drivers_set_lookup == 0x689fe8, "set_lookup moved")
ASSERT(xm1_development_drivers_set_large == 0x68ae24, "set_large moved")
ASSERT(xm1_development_drivers_second_centre == 0x68ecf8, "second_centre moved")
ASSERT(xm1_development_drivers_centre == 0x68f5b0, "centre moved")
ASSERT(SIZEOF(.panics) == 0, "a panic path")
ASSERT(SIZEOF(.forbidden) == 0, "other writable data")
