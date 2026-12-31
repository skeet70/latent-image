/* The wrappers in the stock extents they replace. */
ENTRY(xm1_queue_create)

xm1_stock_error = 0x723398;
xm1_stock_log = 0x41a34;
xm1_stock_note = 0x415a0;
xm1_stock_copy = 0x722054;
xm1_stock_fill = 0x7221c8;
xm1_stock_lock = 0x427d4;
xm1_stock_unlock = 0x427fc;
xm1_stock_mask = 0x7235d8;
xm1_stock_restore = 0x7236b0;
xm1_stock_release_stack = 0x726098;

MEMORY
{
  CYCLIC (rx) : ORIGIN = 0x72337c, LENGTH = 0x723398 - 0x72337c
  AREA (rx) : ORIGIN = 0x723470, LENGTH = 0x7235d8 - 0x723470
  PRIORITY (rx) : ORIGIN = 0x723acc, LENGTH = 0x723b84 - 0x723acc
  DISABLE (rx) : ORIGIN = 0x723efc, LENGTH = 0x723f7c - 0x723efc
  ENABLE (rx) : ORIGIN = 0x723f7c, LENGTH = 0x723ffc - 0x723f7c
  WAKE (rx) : ORIGIN = 0x724144, LENGTH = 0x724218 - 0x724144
  FLAGS (rx) : ORIGIN = 0x724480, LENGTH = 0x724558 - 0x724480
  CREATE (rx) : ORIGIN = 0x7247ac, LENGTH = 0x724974 - 0x7247ac
  DELETE (rx) : ORIGIN = 0x724974, LENGTH = 0x724ad8 - 0x724974
  POLL (rx) : ORIGIN = 0x724ad8, LENGTH = 0x724b68 - 0x724ad8
  HOOK (rx) : ORIGIN = 0x724cbc, LENGTH = 0x724cdc - 0x724cbc
  QUEUE (rx) : ORIGIN = 0x724cdc, LENGTH = 0x724f08 - 0x724cdc
  MESSAGE (rx) : ORIGIN = 0x725214, LENGTH = 0x725318 - 0x725214
  REGISTER (rx) : ORIGIN = 0x725424, LENGTH = 0x7256c4 - 0x725424
  UNREGISTER (rx) : ORIGIN = 0x7256c4, LENGTH = 0x7257a8 - 0x7256c4
  CALLBACK (rx) : ORIGIN = 0x725b54, LENGTH = 0x725b74 - 0x725b54
  CHECK (rx) : ORIGIN = 0x725b74, LENGTH = 0x725c6c - 0x725b74
  STACK (rx) : ORIGIN = 0x725c6c, LENGTH = 0x725dd8 - 0x725c6c
  TERMINATE (rx) : ORIGIN = 0x72612c, LENGTH = 0x72627c - 0x72612c
  STREAM (rx) : ORIGIN = 0x7262cc, LENGTH = 0x726320 - 0x7262cc
  SLEEP (rx) : ORIGIN = 0x728c60, LENGTH = 0x728d24 - 0x728c60
}

SECTIONS
{
  .cyclic : { KEEP(*(.text.xm1_cyclic_dispatch)) } > CYCLIC
  .area : { KEEP(*(.text.xm1_queue_area)) *(.text.*5stock9take_area) } > AREA
  .priority : { KEEP(*(.text.xm1_task_priority)) *(.text.*5stock6called) } > PRIORITY
  .disable : { KEEP(*(.text.xm1_dispatch_disable)) *(.text.*5stock6object) } > DISABLE
  .enable : { KEEP(*(.text.xm1_dispatch_enable)) *(.text.*5stock9semaphore) } > ENABLE
  .wake : { KEEP(*(.text.xm1_task_wake)) } > WAKE
  .flags : { KEEP(*(.text.xm1_flags_wait)) } > FLAGS
  .create : { KEEP(*(.text.xm1_semaphore_create)) } > CREATE
  .delete : { KEEP(*(.text.xm1_semaphore_delete)) } > DELETE
  .poll : { KEEP(*(.text.xm1_semaphore_poll)) } > POLL
  .hook : { KEEP(*(.text.xm1_set_message_hook)) } > HOOK
  .queue : { KEEP(*(.text.xm1_queue_create)) *(.text.*5stock6refuse) *(.text.*5stock6report) } > QUEUE
  .message : { KEEP(*(.text.xm1_message_poll)) } > MESSAGE
  .register : { KEEP(*(.text.xm1_cyclic_register)) *(.text.*5stock8dispatch) } > REGISTER
  .unregister : { KEEP(*(.text.xm1_cyclic_unregister)) } > UNREGISTER
  .callback : { KEEP(*(.text.xm1_set_error_callback)) } > CALLBACK
  .check : { KEEP(*(.text.xm1_stack_check)) } > CHECK
  .stack : { KEEP(*(.text.xm1_task_stack)) } > STACK
  .terminate : { KEEP(*(.text.xm1_task_terminate)) } > TERMINATE
  .stream : { KEEP(*(.text.xm1_stream_start)) } > STREAM
  .sleep : { KEEP(*(.text.xm1_task_sleep)) } > SLEEP
  .rest : { *(.text .text.* .rodata .rodata.*) } > STACK
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > STACK
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(SIZEOF(.forbidden) == 0, "writable data")
