/* The lens link over stock's bodies in `[0x6b7e38, 0x6b92cc)`, `[0x6b93a4, 0x6b9f30)` and `[0x6bda74, 0x6bf944)`, each
   entry other stock code calls at its stock address. */
ENTRY(xm1_lens_link_task)

xm1_lens_task_memory = 0x91a548;
xm1_lens_ring = 0x9737b8;
xm1_lens_link_states = 0x973760;
xm1_lens_link_steps = 0x957a1c;
xm1_lens_registers = 0x95d3c0;
xm1_lens_commands = 0x95b254;
xm1_lens_driver_states = 0x955dd0;
xm1_lens_driver_steps = 0x96c804;
xm1_lens_words = 0x919a34;
xm1_lens_enter_critical = 0x7235d8;
xm1_lens_leave_critical = 0x7236b0;
xm1_lens_current_task = 0x723cb8;
xm1_lens_send = 0x72503c;
xm1_lens_receive = 0x725318;
xm1_lens_setting = 0x69f8fc;
xm1_lens_version = 0x6c65dc;
xm1_lens_request_level = 0x64982c;
xm1_lens_register_interrupt = 0x64e918;
xm1_lens_release_interrupt = 0x64eb20;
xm1_lens_port_open = 0x64a65c;
xm1_lens_port_close = 0x64bd1c;
xm1_lens_port_start = 0x64bf40;
xm1_lens_port_stop = 0x64c1cc;
xm1_lens_port_exchange = 0x64c61c;
xm1_lens_timer_open = 0x64fbc4;
xm1_lens_timer_close = 0x64fcc0;
xm1_lens_timer_start = 0x64fd68;
xm1_lens_timer_stop = 0x652b90;

MEMORY
{
  FRONT (rx) : ORIGIN = 0x6b7e38, LENGTH = 0x6b8194 - 0x6b7e38
  HOLD (rx) : ORIGIN = 0x6b8194, LENGTH = 0x6b8284 - 0x6b8194
  WAIT (rx) : ORIGIN = 0x6b8284, LENGTH = 0x6b83b4 - 0x6b8284
  WATCH (rx) : ORIGIN = 0x6b83b4, LENGTH = 0x6b92cc - 0x6b83b4
  TABLES (rx) : ORIGIN = 0x6b94a0, LENGTH = 0x6b9c68 - 0x6b94a0
  TASK (rx) : ORIGIN = 0x6b9c68, LENGTH = 0x6b9f30 - 0x6b9c68
  MAIN (rx) : ORIGIN = 0x6bda74, LENGTH = 0x6bf944 - 0x6bda74
}

SECTIONS
{
  .hold : { KEEP(*(.text.xm1_lens_hold_pin)) } > HOLD
  .wait : { KEEP(*(.text.xm1_lens_wait_for_edge)) *(.text.*lens_link9attention*4wait*) } > WAIT
  .watch : { KEEP(*(.text.xm1_lens_watch_edges)) *(.text.*lens_link4link*6answer*) *(.text.*lens_link4link*14handle_message*) *(.text.*lens_link4link*7replied*) } > WATCH
  .tables : { KEEP(*(.text.xm1_lens_use_tables)) *(.text.*lens_link4link*4open*) } > TABLES
  .task : { KEEP(*(.text.xm1_lens_link_task)) *(.text.*lens_link4link*5close*) } > TASK
  .front : { *(.text.*lens_link4link*8commands*) *(.text.*lens_link4link*12request_page*) } > FRONT
  .shared : { *(.text .text.* .rodata .rodata.*) } > MAIN
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > MAIN
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(xm1_lens_hold_pin == 0x6b8194, "hold moved")
ASSERT(xm1_lens_wait_for_edge == 0x6b8284, "wait moved")
ASSERT(xm1_lens_watch_edges == 0x6b83b4, "watch moved")
ASSERT(xm1_lens_use_tables == 0x6b94a0, "tables moved")
ASSERT(xm1_lens_link_task == 0x6b9c68, "task moved")
ASSERT(SIZEOF(.forbidden) == 0, "initialized or unplaced writable data")
