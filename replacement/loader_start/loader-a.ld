/* Loader A's start in the stock extents it replaces; the rest of each is the loaders' fill word. */
ENTRY(xm1_loader_entry)

xm1_stock_log = 0x41668;
xm1_stock_power_switch = 0x40df8;
xm1_stock_halt = 0x410fc;
xm1_stock_dispatch = 0x43688;
xm1_record_meeting_missed = 0x6018;
xm1_record_first_task_missing = 0x601c;

/* KD4c's vector bodies (`rtos_exception/vectors-a.ld`). */
INCLUDE vector-entries-a.ld

MEMORY
{
  header (rx) : ORIGIN = 0x40000, LENGTH = 0x40100 - 0x40000
  aborts (rx) : ORIGIN = 0x40128, LENGTH = 0x40168 - 0x40128
  start (rx) : ORIGIN = 0x40368, LENGTH = 0x40b00 - 0x40368
  tick (rx) : ORIGIN = 0x40b24, LENGTH = 0x40c8c - 0x40b24
  fault (rx) : ORIGIN = 0x40cac, LENGTH = 0x40de4 - 0x40cac
  vfp (rx) : ORIGIN = 0x424f8, LENGTH = 0x4252c - 0x424f8
  mask (rx) : ORIGIN = 0x42574, LENGTH = 0x42588 - 0x42574
  mask_bodies (rx) : ORIGIN = 0x4259c, LENGTH = 0x425c8 - 0x4259c
  identity (rx) : ORIGIN = 0x427b8, LENGTH = 0x427d4 - 0x427b8
  unhandled (rx) : ORIGIN = 0x42830, LENGTH = 0x42a98 - 0x42830
  more (rx) : ORIGIN = 0x42b00, LENGTH = 0x42eb0 - 0x42b00
  clear (rx) : ORIGIN = 0x434f0, LENGTH = 0x43550 - 0x434f0
  sync (rx) : ORIGIN = 0x43810, LENGTH = 0x439d8 - 0x43810
  contexts (rx) : ORIGIN = 0x43a3c, LENGTH = 0x43c48 - 0x43a3c
  tasks (rx) : ORIGIN = 0x43e18, LENGTH = 0x43f70 - 0x43e18
  autostart (rx) : ORIGIN = 0x43f9c, LENGTH = 0x44018 - 0x43f9c
  semaphores (rx) : ORIGIN = 0x47580, LENGTH = 0x47604 - 0x47580
  flags (rx) : ORIGIN = 0x48044, LENGTH = 0x480cc - 0x48044
  queues (rx) : ORIGIN = 0x48e38, LENGTH = 0x48edc - 0x48e38
  mailboxes (rx) : ORIGIN = 0x4a9bc, LENGTH = 0x4aa44 - 0x4a9bc
  pools (rx) : ORIGIN = 0x4b38c, LENGTH = 0x4b41c - 0x4b38c
  patch (rx) : ORIGIN = 0x4ccbc, LENGTH = 0x4cd24 - 0x4ccbc
  objects (rx) : ORIGIN = 0x4ce38, LENGTH = 0x4d094 - 0x4ce38
  settings (rx) : ORIGIN = 0x4daa0, LENGTH = 0x4dae0 - 0x4daa0
}

SECTIONS
{
  .header : {
    KEEP(*(.text.loader_header))
    . = 0x40020;
    KEEP(*(.text.loader_entry))
    . = 0x40100;
  } > header =0xf000f0e7
  .aborts : {
    KEEP(*(.text.loader_aborts))
    . = 0x40168;
  } > aborts =0xf000f0e7
  .tick : {
    KEEP(*(.text.loader_tick))
    *(.text.*start_tick_timer*)
    . = 0x40c8c;
  } > tick =0xf000f0e7
  .fault : {
    KEEP(*(.text.loader_fault))
    . = 0x40de4;
  } > fault =0xf000f0e7
  .mask : {
    KEEP(*(.text.loader_mask))
    . = 0x42588;
  } > mask =0xf000f0e7
  .mask_bodies : {
    *(.text.loader_mask_bodies)
    . = 0x425c8;
  } > mask_bodies =0xf000f0e7
  .identity : {
    KEEP(*(.text.loader_identity))
    . = 0x427d4;
  } > identity =0xf000f0e7
  .unhandled : {
    . = 0x42840;
    KEEP(*(.text.loader_unhandled))
    . = 0x42a98;
  } > unhandled =0xf000f0e7
  .clear : {
    *(.text.loader_clear)
    . = 0x43550;
  } > clear =0xf000f0e7
  .contexts : {
    *(.text.*configure_core* .text.*initialize_owner_contexts*)
    . = 0x43c48;
  } > contexts =0xf000f0e7
  .tasks : {
    *(.text.*initialize_tasks*)
    . = 0x43f70;
  } > tasks =0xf000f0e7
  .autostart : {
    *(.text.*autostart_tasks*)
    . = 0x44018;
  } > autostart =0xf000f0e7
  .semaphores : {
    *(.text.*initialize_semaphores*)
    . = 0x47604;
  } > semaphores =0xf000f0e7
  .flags : {
    *(.text.*initialize_event_flags*)
    . = 0x480cc;
  } > flags =0xf000f0e7
  .queues : {
    *(.text.*initialize_data_queues*)
    . = 0x48edc;
  } > queues =0xf000f0e7
  .mailboxes : {
    *(.text.*initialize_mailboxes*)
    . = 0x4aa44;
  } > mailboxes =0xf000f0e7
  .pools : {
    *(.text.*initialize_fixed_pools*)
    . = 0x4b41c;
  } > pools =0xf000f0e7
  .objects : {
    *(.text.*take_lamp*)
    . = 0x4d094;
  } > objects =0xf000f0e7
  .settings : {
    KEEP(*(.text.loader_settings))
    . = 0x4dae0;
  } > settings =0xf000f0e7
  .start : {
    *(.text.xm1_loader_start .text.xm1_primary_initializer_publish .rodata .rodata.*)
    . = 0x40b00;
  } > start =0xf000f0e7
  .more : {
    *(.text .text.*)
    . = 0x42eb0;
  } > more =0xf000f0e7
  .vfp : {
    . = 0x4252c;
  } > vfp =0xf000f0e7
  .sync : {
    . = 0x439d8;
  } > sync =0xf000f0e7
  .patch : {
    . = 0x4cd24;
  } > patch =0xf000f0e7
  .forbidden (NOLOAD) : { *(.data .data.* .bss .bss.* COMMON) } > more
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(xm1_loader_entry == 0x40020, "xm1_loader_entry moved")
ASSERT(xm1_loader_mask_save == 0x42574, "xm1_loader_mask_save moved")
ASSERT(xm1_loader_mask_restore == 0x4257c, "xm1_loader_mask_restore moved")
ASSERT(xm1_loader_identity == 0x427b8, "xm1_loader_identity moved")
ASSERT(xm1_loader_unhandled == 0x42840, "xm1_loader_unhandled moved")
ASSERT(xm1_loader_fault == 0x40cac, "xm1_loader_fault moved")
ASSERT(xm1_loader_fault_hook == 0x40cf4, "xm1_loader_fault_hook moved")
ASSERT(xm1_loader_tick == 0x40b24, "xm1_loader_tick moved")
ASSERT(xm1_loader_tick_hook == 0x40b58, "xm1_loader_tick_hook moved")
ASSERT(SIZEOF(.forbidden) == 0, "writable data")
