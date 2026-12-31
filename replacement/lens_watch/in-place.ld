/* The lens watch over stock's bodies in `[0x6c1858, 0x6c5a7c)`, each entry other stock code calls at its stock address. */
ENTRY(xm1_lens_watch_task)

xm1_lens_watch_memory = 0x96aff4;
xm1_lens_public = 0x95e1d0;
xm1_lens_camera_page = 0x8e1f60;
xm1_lens_boot_power = 0x8e1f5c;
xm1_lens_description = 0x93c544;
xm1_lens_second_page = 0x95ca68;
xm1_lens_class = 0x93ade8;
xm1_lens_last = 0x955970;

xm1_lens_mask = 0x42574;
xm1_lens_unmask = 0x4257c;
xm1_lens_enter_critical = 0x7235d8;
xm1_lens_leave_critical = 0x7236b0;
xm1_lens_current_task = 0x723cb8;
xm1_lens_delay = 0x723ce8;
xm1_lens_notify = 0x724558;
xm1_lens_open_queue = 0x724cdc;
xm1_lens_send = 0x72503c;
xm1_lens_receive = 0x725318;
xm1_lens_start_task = 0x725dd8;
xm1_lens_error_event = 0x726c74;
xm1_lens_key = 0x6a1b40;
xm1_lens_setting = 0x69f8fc;
xm1_lens_timer_start = 0x69b328;
xm1_lens_timer_cancel = 0x69b7a4;
xm1_lens_register_interrupt = 0x64e918;
xm1_lens_release_interrupt = 0x64eb20;
xm1_lens_hold_pin = 0x6b8194;
xm1_lens_wait_for_edge = 0x6b8284;
xm1_lens_stop_stabilizer = 0x6b7850;
xm1_lens_use_tables = 0x6b94a0;
xm1_lens_ask_725c = 0x6b9f30;
xm1_lens_ask_page = 0x6ba3d8;
xm1_lens_give_page = 0x6ba44c;
xm1_lens_ask_7202 = 0x6ba648;
xm1_lens_ask_7217 = 0x6bcbec;
xm1_lens_ask_7216 = 0x6bcc78;
xm1_lens_ask_7215 = 0x6bcd04;
xm1_lens_ask_7214 = 0x6bcd90;
xm1_lens_ask_7211 = 0x6bcf44;
xm1_lens_ask_7210 = 0x6bcfd0;
xm1_lens_ask_720f = 0x6bd088;
xm1_lens_ask_720e = 0x6bd140;
xm1_lens_ask_720d = 0x6bd1f8;
xm1_lens_ask_720c = 0x6bd2a8;
xm1_lens_ask_7209 = 0x6bd45c;
xm1_lens_ask_7208 = 0x6bd4e8;
xm1_lens_ask_7207 = 0x6bd5b4;
xm1_lens_ask_suspend = 0x6bd680;
xm1_lens_ask_resume = 0x6bd71c;
xm1_lens_ask_close = 0x6bd8d0;
xm1_lens_ask_open = 0x6bd934;
xm1_lens_watch_value = 0x6c5b54;
xm1_lens_forget_value = 0x6c5bd8;
xm1_lens_note_error = 0x6c6024;
xm1_lens_version = 0x6c65dc;
xm1_lens_forget_class = 0x6c69f4;
xm1_lens_accepted = 0x6c6abc;
xm1_lens_named = 0x6a2cf0;

MEMORY
{
  FRONT (rx) : ORIGIN = 0x6c1858, LENGTH = 0x6c2c08 - 0x6c1858
  MAIN (rx) : ORIGIN = 0x6c2c08, LENGTH = 0x6c4ba4 - 0x6c2c08
  ORDER (rx) : ORIGIN = 0x6c4ba4, LENGTH = 0x6c4bec - 0x6c4ba4
  STATUS (rx) : ORIGIN = 0x6c4bec, LENGTH = 0x6c4c24 - 0x6c4bec
  PHASE (rx) : ORIGIN = 0x6c4c24, LENGTH = 0x6c4c44 - 0x6c4c24
  RING (rx) : ORIGIN = 0x6c4c44, LENGTH = 0x6c4c68 - 0x6c4c44
  VERSION (rx) : ORIGIN = 0x6c4c68, LENGTH = 0x6c5768 - 0x6c4c68
  ONCE (rx) : ORIGIN = 0x6c5768, LENGTH = 0x6c5808 - 0x6c5768
  ONCE_7217 (rx) : ORIGIN = 0x6c5808, LENGTH = 0x6c5870 - 0x6c5808
  ONCE_7211 (rx) : ORIGIN = 0x6c5870, LENGTH = 0x6c58d8 - 0x6c5870
  SEND (rx) : ORIGIN = 0x6c58d8, LENGTH = 0x6c5924 - 0x6c58d8
  CREATE (rx) : ORIGIN = 0x6c5924, LENGTH = 0x6c59ac - 0x6c5924
  LOOK (rx) : ORIGIN = 0x6c59ac, LENGTH = 0x6c59ec - 0x6c59ac
  ATTACH (rx) : ORIGIN = 0x6c59ec, LENGTH = 0x6c5a54 - 0x6c59ec
  STOP (rx) : ORIGIN = 0x6c5a54, LENGTH = 0x6c5a7c - 0x6c5a54
}

SECTIONS
{
  .alternate : { KEEP(*(.text.xm1_lens_alternate_pulled)) } > MAIN
  .order : { KEEP(*(.text.xm1_lens_set_order)) } > ORDER
  .status : { KEEP(*(.text.xm1_lens_status)) } > STATUS
  .phase : { KEEP(*(.text.xm1_lens_phase)) } > PHASE
  .ring : { KEEP(*(.text.xm1_lens_want_ring)) } > RING
  .version : { KEEP(*(.text.xm1_lens_camera_version)) *(.text.*12status_changed*) *(.text.*13answered_once*) *(.text.*Services3ask*) *(.text.*7pass_on*) *(.text.*6judged*) *(.text.*10wait_ended*) } > VERSION
  .once : { KEEP(*(.text.xm1_lens_answer_7210)) *(.text.*10close_link*) } > ONCE
  .once_7217 : { KEEP(*(.text.xm1_lens_answer_7217)) *(.text.*12wake_waiting*) } > ONCE_7217
  .once_7211 : { KEEP(*(.text.xm1_lens_answer_7211)) *(.text.*5stock4pass*) } > ONCE_7211
  .send : { KEEP(*(.text.xm1_lens_watch_send)) } > SEND
  .create : { KEEP(*(.text.xm1_lens_watch_create)) } > CREATE
  .look : { KEEP(*(.text.xm1_lens_look)) } > LOOK
  .attach : { KEEP(*(.text.xm1_lens_attach)) } > ATTACH
  .stop : { KEEP(*(.text.xm1_lens_stop)) } > STOP
  .front : { *(.text.*13leave_cut_off*) *(.text.*11report_lens*) *(.text.*6valued*) *(.text.*8identify*) *(.text.*8classify*) *(.text.*9set_class*) *(.text.*6finish*) *(.text.*6attach*) *(.text.*6supply4rest*) *(.text.*10judge_page*) } > FRONT
  .task : { KEEP(*(.text.xm1_lens_watch_task)) } > MAIN
  .shared : { *(.text .text.* .rodata .rodata.*) } > MAIN
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > MAIN
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(xm1_lens_alternate_pulled == 0x6c2c08, "alternate moved")
ASSERT(xm1_lens_set_order == 0x6c4ba4, "order moved")
ASSERT(xm1_lens_status == 0x6c4bec, "status moved")
ASSERT(xm1_lens_phase == 0x6c4c24, "phase moved")
ASSERT(xm1_lens_want_ring == 0x6c4c44, "ring moved")
ASSERT(xm1_lens_camera_version == 0x6c4c68, "version moved")
ASSERT(xm1_lens_answer_7210 == 0x6c5768, "answer 7210 moved")
ASSERT(xm1_lens_answer_7217 == 0x6c5808, "answer 7217 moved")
ASSERT(xm1_lens_answer_7211 == 0x6c5870, "answer 7211 moved")
ASSERT(xm1_lens_watch_send == 0x6c58d8, "send moved")
ASSERT(xm1_lens_watch_create == 0x6c5924, "create moved")
ASSERT(xm1_lens_look == 0x6c59ac, "look moved")
ASSERT(xm1_lens_attach == 0x6c59ec, "attach moved")
ASSERT(xm1_lens_stop == 0x6c5a54, "stop moved")
ASSERT(SIZEOF(.forbidden) == 0, "initialized or unplaced writable data")
