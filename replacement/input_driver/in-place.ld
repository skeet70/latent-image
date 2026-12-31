/* The keys, dials and shutter button in the five stock extents they replace, with their state in the RAM of stock's
   pending codes and their telemetry in the start's copy of the early codes. */
ENTRY(xm1_input_scan)

xm1_input_rows = 0x828120;
xm1_input_remote = 0x82809c;
xm1_input_power_word = 0x8280b8;
xm1_input_handlers = 0x82810c;
xm1_input_scan_timer = 0x89f7c8;
xm1_input_power_countdown = 0x89f7d4;
xm1_input_slots = 0x93c4f0;
xm1_input_start_callback = 0x95b074;
xm1_input_voltages = 0x96b570;
xm1_input_supply_sample = 0x96cfec;
xm1_input_pads = 0x7c9124;
xm1_input_ticks = 0x400c0800;

xm1_input_post = 0x6a1b40;
xm1_input_card_abort = 0x71f68c;
xm1_input_card_clear = 0x6fae5c;
xm1_input_request_level = 0x64982c;
xm1_input_attach = 0x64e918;
xm1_input_detach = 0x64eb20;
xm1_input_refresh_voltages = 0x6a03a8;
xm1_input_read_voltage = 0x6495b8;
xm1_input_read_power = 0x6a5920;
xm1_input_configuration = 0x69f8fc;
xm1_input_start_power = 0x6a0108;
xm1_input_early_posts = 0x73acb4;
xm1_input_start_devices = 0x6a01d4;
xm1_input_start_scan_timer = 0x6a02ac;
xm1_input_start_timer = 0x6b795c;
xm1_input_dispatch_off = 0x723efc;
xm1_input_dispatch_on = 0x723f7c;
xm1_input_lens_callback = 0x6c5b54;
xm1_input_lens_ring_moved = 0x6a3f1c;
xm1_input_lens_position_moved = 0x6a3ab0;
memcpy = 0x89d908;
__aeabi_memcpy = 0x89d908;
__aeabi_memcpy4 = 0x89d908;

MEMORY
{
  R0 (rx) : ORIGIN = 0x6a03f0, LENGTH = 0x6a0bb0 - 0x6a03f0
  E1 (rx) : ORIGIN = 0x6a0bb0, LENGTH = 4
  R1 (rx) : ORIGIN = 0x6a0bb4, LENGTH = 0x6a0cc4 - 0x6a0bb4
  E2 (rx) : ORIGIN = 0x6a0cc4, LENGTH = 4
  R2 (rx) : ORIGIN = 0x6a0cc8, LENGTH = 0x6a0d00 - 0x6a0cc8
  E3 (rx) : ORIGIN = 0x6a0d00, LENGTH = 4
  R3 (rx) : ORIGIN = 0x6a0d04, LENGTH = 0x6a0d40 - 0x6a0d04
  E4 (rx) : ORIGIN = 0x6a0d40, LENGTH = 4
  R4 (rx) : ORIGIN = 0x6a0d44, LENGTH = 0x6a1ad0 - 0x6a0d44
  E5 (rx) : ORIGIN = 0x6a1ad0, LENGTH = 4
  R5 (rx) : ORIGIN = 0x6a1ad4, LENGTH = 0x6a1b40 - 0x6a1ad4
  E6 (rx) : ORIGIN = 0x6a1c50, LENGTH = 4
  R6 (rx) : ORIGIN = 0x6a1c54, LENGTH = 0x6a1e5c - 0x6a1c54
  E7 (rx) : ORIGIN = 0x6a1e5c, LENGTH = 4
  R7 (rx) : ORIGIN = 0x6a1e60, LENGTH = 0x6a27a8 - 0x6a1e60
  E8 (rx) : ORIGIN = 0x6a27a8, LENGTH = 4
  R8 (rx) : ORIGIN = 0x6a27ac, LENGTH = 0x6a282c - 0x6a27ac
  E9 (rx) : ORIGIN = 0x6a282c, LENGTH = 4
  R9 (rx) : ORIGIN = 0x6a2830, LENGTH = 0x6a299c - 0x6a2830
  E10 (rx) : ORIGIN = 0x6a2d00, LENGTH = 4
  R10 (rx) : ORIGIN = 0x6a2d04, LENGTH = 0x6a2f44 - 0x6a2d04
  E11 (rx) : ORIGIN = 0x6a2f44, LENGTH = 8
  E12 (rx) : ORIGIN = 0x6a2f58, LENGTH = 8
  E13 (rx) : ORIGIN = 0x6a2f6c, LENGTH = 8
  E14 (rx) : ORIGIN = 0x6a2f80, LENGTH = 8
  E15 (rx) : ORIGIN = 0x6a2f94, LENGTH = 8
  R15 (rx) : ORIGIN = 0x6a2f9c, LENGTH = 0x6a33f0 - 0x6a2f9c
  E16 (rx) : ORIGIN = 0x6a33f0, LENGTH = 4
  R16 (rx) : ORIGIN = 0x6a33f4, LENGTH = 0x6a3698 - 0x6a33f4
  E17 (rx) : ORIGIN = 0x6a3b4c, LENGTH = 4
  R17 (rx) : ORIGIN = 0x6a3b50, LENGTH = 0x6a3f1c - 0x6a3b50
  E18 (rx) : ORIGIN = 0x6a406c, LENGTH = 4
  R18 (rx) : ORIGIN = 0x6a4070, LENGTH = 0x6a4310 - 0x6a4070
  STATE (rw) : ORIGIN = 0x91a6bc, LENGTH = 0x91a760 - 0x91a6bc
  TELEMETRY (rw) : ORIGIN = 0x91690c, LENGTH = 0x917c10 - 0x91690c
}

SECTIONS
{
  .e1 : { KEEP(*(.entry.6a0bb0)) } > E1
  .e2 : { KEEP(*(.entry.6a0cc4)) } > E2
  .e3 : { KEEP(*(.entry.6a0d00)) } > E3
  .e4 : { KEEP(*(.entry.6a0d40)) } > E4
  .e5 : { KEEP(*(.entry.6a1ad0)) } > E5
  .e6 : { KEEP(*(.entry.6a1c50)) } > E6
  .e7 : { KEEP(*(.entry.6a1e5c)) } > E7
  .e8 : { KEEP(*(.entry.6a27a8)) } > E8
  .e9 : { KEEP(*(.entry.6a282c)) } > E9
  .e10 : { KEEP(*(.entry.6a2d00)) } > E10
  .e11 : { KEEP(*(.entry.6a2f44)) } > E11
  .e12 : { KEEP(*(.entry.6a2f58)) } > E12
  .e13 : { KEEP(*(.entry.6a2f6c)) } > E13
  .e14 : { KEEP(*(.entry.6a2f80)) } > E14
  .e15 : { KEEP(*(.entry.6a2f94)) } > E15
  .e16 : { KEEP(*(.entry.6a33f0)) } > E16
  .e17 : { KEEP(*(.entry.6a3b4c)) } > E17
  .e18 : { KEEP(*(.entry.6a406c)) } > E18
  .r4 : { *(.text.xm1_input_scan) *(.text.*6Driver*13follow_remote*) *(.text.*9Telemetry*) } > R4
  .r7 : { *(.text.xm1_input_start) *(.text.*6Driver*18load_supply_limits*) *(.text.*6Driver*6sample*) *(.text.*6Driver*6settle*) } > R7
  .r0 : { *(.text.xm1_input_early_start) *(.text.xm1_input_scan_dials) *(.text.xm1_input_start_dials) *(.text.*6Driver*7deliver*) } > R0
  .r15 : { *(.text.xm1_input_shutter) *(.text.xm1_input_supply_state) *(.text.xm1_input_release_all) *(.text.xm1_input_set_repeat) } > R15
  .r17 : { *(.text.*6Driver*) *(.text.*6driver*) } > R17
  .r16 : { *(.text .text.* .rodata .rodata.*) } > R16
  .state (NOLOAD) : { *(.bss.*STATE*) } > STATE
  .telemetry (NOLOAD) : { *(.bss.*TELEMETRY*) } > TELEMETRY
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > R5
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(xm1_input_power_countdown == 0x89f7d4, "the power interrupt's handler sets another countdown")
ASSERT(SIZEOF(.forbidden) == 0, "initialized or unplaced writable data")
