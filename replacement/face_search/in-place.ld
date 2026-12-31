/* The search for faces over stock's bodies: its entries at stock's addresses, the rest behind them. The owned Root calls
   the list and the reset at `0x106a2f0` and `0x106d02c`, where stock's entries lead. The two tables of the
   block at `0x106f3e8` and `0x1070408` stay. Its state is at the start of stock's
   `[0x14d85f0, 0x14ddb50)`. */
ENTRY(xm1_faces_task)

xm1_faces_current_task = 0x723cb8;
xm1_faces_post = 0x72503c;
xm1_faces_receive = 0x725318;
xm1_faces_enter_critical = 0x7235d8;
xm1_faces_leave_critical = 0x7236b0;
xm1_faces_sleep_ticks = 0x723ce8;
xm1_faces_hold = 0x723ffc;
xm1_faces_ticks = 0x7257a8;
xm1_faces_settle_memory = 0x42634;
xm1_faces_configuration = 0x69f8fc;
xm1_faces_held = 0x6a3a6c;
xm1_faces_await_assets = 0x73aca4;
xm1_faces_load_classifiers = 0x6aa838;
xm1_faces_set_clock = 0x6499d0;
xm1_faces_open_gate = 0x649c4c;
xm1_faces_close_gate = 0x649ddc;
xm1_faces_attach = 0x64e918;
xm1_faces_detach = 0x64eb20;
xm1_faces_timer_start = 0x69b328;
xm1_faces_timer_cancel = 0x69b7a4;

MEMORY
{
  ENTRIES (rx) : ORIGIN = 0x106631c, LENGTH = 0x1066428 - 0x106631c
  SEARCH (rx) : ORIGIN = 0x106647c, LENGTH = 0x106a2f0 - 0x106647c
  ROOT_LIST (rx) : ORIGIN = 0x106a2f0, LENGTH = 0x106a2f4 - 0x106a2f0
  REST (rx) : ORIGIN = 0x106a2f4, LENGTH = 0x106ceec - 0x106a2f4
  TASK (rx) : ORIGIN = 0x106ceec, LENGTH = 0x106cef0 - 0x106ceec
  ROOT_RESET (rx) : ORIGIN = 0x106d02c, LENGTH = 0x106d030 - 0x106d02c
  LIST (rx) : ORIGIN = 0x106d030, LENGTH = 0x106f3e8 - 0x106d030
  STATE (rw) : ORIGIN = 0x14d85f0, LENGTH = 0x14daa48 - 0x14d85f0
}

SECTIONS
{
  .entries : { KEEP(*(.text.entries)) } > ENTRIES
  .task : { KEEP(*(.text.task)) } > TASK
  .list : { KEEP(*(.text.xm1_faces_list .text.xm1_faces_search)) *(.text.*steady*) } > LIST
  .constants : { *(.rodata .rodata.*) } > LIST
  .search : { KEEP(*(.text.xm1_faces_task)) *(.text.*stock*collect* .text.*stock*begin* .text.*stock*handle*) } > SEARCH
  .root_list : { KEEP(*(.text.root_list)) } > ROOT_LIST
  .root_reset : { KEEP(*(.text.root_reset)) } > ROOT_RESET
  .rest : { KEEP(*(.text.xm1_faces_*)) *(.text .text.*) } > REST
  .state (NOLOAD) : { *(.bss.*STATE*) } > STATE
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > SEARCH
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(xm1_faces_entry_start == 0x106631c, "start moved")
ASSERT(xm1_faces_entry_close == 0x106635c, "close moved")
ASSERT(xm1_faces_entry_search == 0x106636c, "search moved")
ASSERT(xm1_faces_entry_reset == 0x106637c, "reset moved")
ASSERT(xm1_faces_entry_list == 0x106638c, "list moved")
ASSERT(xm1_faces_entry_cancel == 0x106639c, "cancel moved")
ASSERT(xm1_faces_entry_find_names == 0x10663d0, "the search for names moved")
ASSERT(xm1_faces_entry_load == 0x10663e0, "load moved")
ASSERT(xm1_faces_entry_set_name == 0x1066418, "the name moved")
ASSERT(xm1_faces_entry_task == 0x106ceec, "the task moved")
ASSERT(xm1_faces_entry_root_list == 0x106a2f0, "the Root's list moved")
ASSERT(xm1_faces_entry_root_reset == 0x106d02c, "the Root's reset moved")
ASSERT(SIZEOF(.forbidden) == 0, "initialized or unplaced writable data")
