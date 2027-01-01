/* The lens's profile over stock's bodies in `[0x6bf944, 0x6c1768)`, each entry other stock code calls at its stock address. */
ENTRY(xm1_lens_data_task)

xm1_lens_data_loading = 0x956774;
xm1_lens_data_directory = 0x919b40;
xm1_lens_public = 0x95e1d0;
xm1_lens_description = 0x93c544;
xm1_lens_profile_unreadable = 0x96b3fa;

xm1_lens_copy = 0x4357c;
xm1_lens_enter_critical = 0x7235d8;
xm1_lens_leave_critical = 0x7236b0;
xm1_lens_current_task = 0x723cb8;
xm1_lens_delay = 0x723ce8;
xm1_lens_wait_events = 0x7243a8;
xm1_lens_notify = 0x724558;
xm1_lens_forget_events = 0x724638;
xm1_lens_open_queue = 0x724cdc;
xm1_lens_send = 0x72503c;
xm1_lens_receive = 0x725318;
xm1_lens_start_task = 0x725dd8;
xm1_lens_setting = 0x69f8fc;
xm1_lens_settings_address = 0x6a0010;
xm1_lens_ask_page = 0x6ba3d8;
xm1_lens_ask_page_count = 0x6bbdc0;
xm1_lens_pause_polling = 0x6c5a7c;
xm1_lens_resume_polling = 0x6c5aa4;
xm1_lens_use_new_tables = 0x6c5b20;
xm1_lens_read_default_profile = 0x6aa1fc;
xm1_lens_read_stored_profile = 0x6ac16c;
xm1_lens_read_directory = 0x6ac1c4;
xm1_lens_refresh_calibration = 0x72c844;
xm1_lens_prepare_calibration = 0x772e70;

MEMORY
{
  MAIN (rx) : ORIGIN = 0x6bf944, LENGTH = 0x6c08ac - 0x6bf944
  CREATE (rx) : ORIGIN = 0x6c08ac, LENGTH = 0x6c0948 - 0x6c08ac
  LOAD (rx) : ORIGIN = 0x6c1444, LENGTH = 0x6c149c - 0x6c1444
  TITLE (rx) : ORIGIN = 0x6c1630, LENGTH = 0x6c16bc - 0x6c1630
  NUMBER (rx) : ORIGIN = 0x6c16bc, LENGTH = 0x6c176c - 0x6c16bc
  KNOWN (rx) : ORIGIN = 0x6c6abc, LENGTH = 0x6c6b08 - 0x6c6abc
}

SECTIONS
{
  .create : { KEEP(*(.text.xm1_lens_data_create)) } > CREATE
  .load : { KEEP(*(.text.xm1_lens_data_load)) } > LOAD
  .title : { KEEP(*(.text.xm1_lens_profile_title)) } > TITLE
  .number : { KEEP(*(.text.xm1_lens_profile_number)) } > NUMBER
  .known : { KEEP(*(.text.xm1_lens_data_known)) } > KNOWN
  .task : { KEEP(*(.text.xm1_lens_data_task)) } > MAIN
  .shared : { *(.text .text.* .rodata .rodata.*) } > MAIN
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > MAIN
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(xm1_lens_data_create == 0x6c08ac, "create moved")
ASSERT(xm1_lens_data_load == 0x6c1444, "load moved")
ASSERT(xm1_lens_profile_title == 0x6c1630, "title moved")
ASSERT(xm1_lens_profile_number == 0x6c16bc, "number moved")
ASSERT(xm1_lens_data_known == 0x6c6abc, "known moved")
ASSERT(SIZEOF(.forbidden) == 0, "initialized or unplaced writable data")
