/* Loader B's start in the stock extents it replaces; the rest of each is the loaders' fill word. */
ENTRY(xm1_loader_entry)

xm1_stock_log = 0xd1668;
xm1_stock_power_switch = 0xd0df8;
xm1_stock_halt = 0xd10fc;
xm1_stock_dispatch = 0xd3688;

/* KD4c's vector bodies (`rtos_exception/vectors-b.ld`). */
INCLUDE vector-entries-b.ld

MEMORY
{
  header (rx) : ORIGIN = 0xd0000, LENGTH = 0xd0100 - 0xd0000
  aborts (rx) : ORIGIN = 0xd0128, LENGTH = 0xd0168 - 0xd0128
  start (rx) : ORIGIN = 0xd0368, LENGTH = 0xd0b00 - 0xd0368
  tick (rx) : ORIGIN = 0xd0b24, LENGTH = 0xd0c8c - 0xd0b24
  fault (rx) : ORIGIN = 0xd0cac, LENGTH = 0xd0de4 - 0xd0cac
  vfp (rx) : ORIGIN = 0xd24f8, LENGTH = 0xd252c - 0xd24f8
  mask (rx) : ORIGIN = 0xd2574, LENGTH = 0xd2588 - 0xd2574
  mask_bodies (rx) : ORIGIN = 0xd259c, LENGTH = 0xd25c8 - 0xd259c
  identity (rx) : ORIGIN = 0xd27b8, LENGTH = 0xd27d4 - 0xd27b8
  unhandled (rx) : ORIGIN = 0xd2830, LENGTH = 0xd2a98 - 0xd2830
  more (rx) : ORIGIN = 0xd2b00, LENGTH = 0xd2eb0 - 0xd2b00
  clear (rx) : ORIGIN = 0xd34f0, LENGTH = 0xd3550 - 0xd34f0
  sync (rx) : ORIGIN = 0xd3810, LENGTH = 0xd398c - 0xd3810
  contexts (rx) : ORIGIN = 0xd39f0, LENGTH = 0xd3c04 - 0xd39f0
  reset (rx) : ORIGIN = 0xd3d8c, LENGTH = 0xd3dd4 - 0xd3d8c
  tasks (rx) : ORIGIN = 0xd3dd4, LENGTH = 0xd3f2c - 0xd3dd4
  autostart (rx) : ORIGIN = 0xd3f58, LENGTH = 0xd3fd4 - 0xd3f58
  semaphores (rx) : ORIGIN = 0xd7540, LENGTH = 0xd75c4 - 0xd7540
  flags (rx) : ORIGIN = 0xd8004, LENGTH = 0xd808c - 0xd8004
  queues (rx) : ORIGIN = 0xd8df8, LENGTH = 0xd8e9c - 0xd8df8
  mailboxes (rx) : ORIGIN = 0xda97c, LENGTH = 0xdaa04 - 0xda97c
  pools (rx) : ORIGIN = 0xdb34c, LENGTH = 0xdb3dc - 0xdb34c
  cyclic (rx) : ORIGIN = 0xdbdfc, LENGTH = 0xdbe44 - 0xdbdfc
  patch (rx) : ORIGIN = 0xdcc7c, LENGTH = 0xdcce4 - 0xdcc7c
  objects (rx) : ORIGIN = 0xdcdf8, LENGTH = 0xdd054 - 0xdcdf8
  settings (rx) : ORIGIN = 0xdda64, LENGTH = 0xddaa0 - 0xdda64
}

SECTIONS
{
  .header : {
    KEEP(*(.text.loader_header))
    . = 0xd0020;
    KEEP(*(.text.loader_entry))
    . = 0xd0100;
  } > header =0xf000f0e7
  .aborts : {
    KEEP(*(.text.loader_aborts))
    . = 0xd0168;
  } > aborts =0xf000f0e7
  .tick : {
    KEEP(*(.text.loader_tick))
    *(.text.*start_tick_timer*)
    . = 0xd0c8c;
  } > tick =0xf000f0e7
  .fault : {
    KEEP(*(.text.loader_fault))
    . = 0xd0de4;
  } > fault =0xf000f0e7
  .mask : {
    KEEP(*(.text.loader_mask))
    . = 0xd2588;
  } > mask =0xf000f0e7
  .mask_bodies : {
    *(.text.loader_mask_bodies)
    . = 0xd25c8;
  } > mask_bodies =0xf000f0e7
  .identity : {
    KEEP(*(.text.loader_identity))
    . = 0xd27d4;
  } > identity =0xf000f0e7
  .unhandled : {
    . = 0xd2840;
    KEEP(*(.text.loader_unhandled))
    . = 0xd2a98;
  } > unhandled =0xf000f0e7
  .clear : {
    *(.text.loader_clear)
    . = 0xd3550;
  } > clear =0xf000f0e7
  .contexts : {
    *(.text.*configure_core* .text.*initialize_owner_contexts*)
    . = 0xd3c04;
  } > contexts =0xf000f0e7
  .reset : {
    KEEP(*(.text.loader_reset_task))
    . = 0xd3dd4;
  } > reset =0xf000f0e7
  .tasks : {
    *(.text.*initialize_tasks*)
    . = 0xd3f2c;
  } > tasks =0xf000f0e7
  .autostart : {
    *(.text.*autostart_tasks*)
    . = 0xd3fd4;
  } > autostart =0xf000f0e7
  .semaphores : {
    *(.text.*initialize_semaphores*)
    . = 0xd75c4;
  } > semaphores =0xf000f0e7
  .flags : {
    *(.text.*initialize_event_flags*)
    . = 0xd808c;
  } > flags =0xf000f0e7
  .queues : {
    *(.text.*initialize_data_queues*)
    . = 0xd8e9c;
  } > queues =0xf000f0e7
  .mailboxes : {
    *(.text.*initialize_mailboxes*)
    . = 0xdaa04;
  } > mailboxes =0xf000f0e7
  .pools : {
    *(.text.*initialize_fixed_pools*)
    . = 0xdb3dc;
  } > pools =0xf000f0e7
  .cyclic : {
    . = 0xdbe44;
  } > cyclic =0xf000f0e7
  .objects : {
    . = 0xdd054;
  } > objects =0xf000f0e7
  .settings : {
    KEEP(*(.text.loader_settings))
    . = 0xddaa0;
  } > settings =0xf000f0e7
  .start : {
    *(.text.xm1_loader_start .text.xm1_primary_initializer_publish .rodata .rodata.*)
    . = 0xd0b00;
  } > start =0xf000f0e7
  .more : {
    *(.text .text.*)
    . = 0xd2eb0;
  } > more =0xf000f0e7
  .vfp : {
    . = 0xd252c;
  } > vfp =0xf000f0e7
  .sync : {
    . = 0xd398c;
  } > sync =0xf000f0e7
  .patch : {
    . = 0xdcce4;
  } > patch =0xf000f0e7
  .forbidden (NOLOAD) : { *(.data .data.* .bss .bss.* COMMON) } > more
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(xm1_loader_entry == 0xd0020, "xm1_loader_entry moved")
ASSERT(xm1_loader_mask_save == 0xd2574, "xm1_loader_mask_save moved")
ASSERT(xm1_loader_mask_restore == 0xd257c, "xm1_loader_mask_restore moved")
ASSERT(xm1_loader_identity == 0xd27b8, "xm1_loader_identity moved")
ASSERT(xm1_loader_unhandled == 0xd2840, "xm1_loader_unhandled moved")
ASSERT(xm1_loader_fault == 0xd0cac, "xm1_loader_fault moved")
ASSERT(xm1_loader_fault_hook == 0xd0cf4, "xm1_loader_fault_hook moved")
ASSERT(xm1_loader_tick == 0xd0b24, "xm1_loader_tick moved")
ASSERT(xm1_loader_tick_hook == 0xd0b58, "xm1_loader_tick_hook moved")
ASSERT(xm1_loader_reset_task == 0xd3d8c, "xm1_loader_reset_task moved")
ASSERT(SIZEOF(.forbidden) == 0, "writable data")
