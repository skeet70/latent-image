/* The parameter registers over stock's bodies: the packers in `[0x6913a8, 0x693c94)`, what the entries share in
   `[0x693df8, 0x6942e4)`, and the entries of live view's configuration in `[0xd5d268, 0xd5d294)`, `[0xd5dfd4, 0xd5dfec)` and
   `[0xd5e1b8, 0xd5e564)`. */
ENTRY(xm1_image_parameters_pack_0)

xm1_image_parameters_snapshot = 0x14c6b24;
xm1_image_parameters_acquire = 0xda1b4c;
xm1_image_parameters_release = 0xda1d48;
xm1_image_parameters_compute_16 = 0xd6415c;
xm1_image_parameters_choose = 0xd64850;
xm1_image_parameters_compute_17 = 0xd64424;
xm1_image_parameters_compute_20a = 0xd64800;
xm1_image_parameters_compute_20b = 0xd64914;
xm1_image_parameters_compute_21 = 0xd649b4;
xm1_image_parameters_compute_22 = 0xd64b5c;
xm1_image_parameters_compute_23 = 0xd656ac;
xm1_image_parameters_compute_24 = 0xd653e8;
xm1_image_parameters_compute_25 = 0xd6541c;
xm1_image_parameters_compute_26 = 0xd65524;
xm1_image_parameters_compute_27 = 0xd655f4;
xm1_image_parameters_compute_19a = 0xd6579c;
xm1_image_parameters_compute_19b = 0xd65834;
xm1_image_parameters_compute_28 = 0xd658a0;
xm1_image_parameters_compute_29a = 0xd659bc;
xm1_image_parameters_compute_29b = 0xd65ce4;
xm1_image_parameters_compute_29c = 0xd65e90;
xm1_image_parameters_compute_29d = 0xd65ee8;
xm1_image_parameters_compute_29e = 0xd65f94;
xm1_image_parameters_compute_29f = 0xd660fc;
xm1_image_parameters_compute_30 = 0xd662a0;
xm1_image_parameters_compute_last_30 = 0xd663e0;

MEMORY
{
  PACK_0 (rx) : ORIGIN = 0x6913a8, LENGTH = 0x69191c - 0x6913a8
  PACK_1 (rx) : ORIGIN = 0x69191c, LENGTH = 0x691e28 - 0x69191c
  PACK_2 (rx) : ORIGIN = 0x691e28, LENGTH = 0x691f74 - 0x691e28
  PACK_3 (rx) : ORIGIN = 0x691f74, LENGTH = 0x692190 - 0x691f74
  PACK_4 (rx) : ORIGIN = 0x692190, LENGTH = 0x6923d0 - 0x692190
  PACK_5 (rx) : ORIGIN = 0x6923d0, LENGTH = 0x6926e0 - 0x6923d0
  PACK_6 (rx) : ORIGIN = 0x6926e0, LENGTH = 0x692a88 - 0x6926e0
  PACK_7 (rx) : ORIGIN = 0x692a88, LENGTH = 0x692b8c - 0x692a88
  PACK_8 (rx) : ORIGIN = 0x692b8c, LENGTH = 0x692ce8 - 0x692b8c
  PACK_9 (rx) : ORIGIN = 0x692ce8, LENGTH = 0x692e14 - 0x692ce8
  PACK_10 (rx) : ORIGIN = 0x692e14, LENGTH = 0x69322c - 0x692e14
  PACK_11 (rx) : ORIGIN = 0x69322c, LENGTH = 0x693390 - 0x69322c
  PACK_12 (rx) : ORIGIN = 0x693390, LENGTH = 0x6934dc - 0x693390
  PACK_13 (rx) : ORIGIN = 0x6934dc, LENGTH = 0x693aec - 0x6934dc
  PACK_14 (rx) : ORIGIN = 0x693aec, LENGTH = 0x693c94 - 0x693aec
  RELEASE_USES (rx) : ORIGIN = 0xd5d268, LENGTH = 0xd5d27c - 0xd5d268
  RELEASE_PARAMETERS (rx) : ORIGIN = 0xd5d27c, LENGTH = 0xd5d294 - 0xd5d27c
  CHOOSE_FOR (rx) : ORIGIN = 0xd5dfd4, LENGTH = 0xd5dfec - 0xd5dfd4
  CLEAR_DONE (rx) : ORIGIN = 0xd5e1b8, LENGTH = 0xd5e1d4 - 0xd5e1b8
  PACK_DONE (rx) : ORIGIN = 0xd5e1d4, LENGTH = 0xd5e1f4 - 0xd5e1d4
  WRITE_DONE (rx) : ORIGIN = 0xd5e1f4, LENGTH = 0xd5e208 - 0xd5e1f4
  MARK_16 (rx) : ORIGIN = 0xd5e208, LENGTH = 0xd5e240 - 0xd5e208
  ASK_FIRST (rx) : ORIGIN = 0xd5e240, LENGTH = 0xd5e258 - 0xd5e240
  MARK_17 (rx) : ORIGIN = 0xd5e258, LENGTH = 0xd5e284 - 0xd5e258
  MARK_18 (rx) : ORIGIN = 0xd5e284, LENGTH = 0xd5e2d4 - 0xd5e284
  MARK_20 (rx) : ORIGIN = 0xd5e2d4, LENGTH = 0xd5e310 - 0xd5e2d4
  MARK_21 (rx) : ORIGIN = 0xd5e310, LENGTH = 0xd5e33c - 0xd5e310
  MARK_22 (rx) : ORIGIN = 0xd5e33c, LENGTH = 0xd5e368 - 0xd5e33c
  MARK_23 (rx) : ORIGIN = 0xd5e368, LENGTH = 0xd5e394 - 0xd5e368
  MARK_24 (rx) : ORIGIN = 0xd5e394, LENGTH = 0xd5e3c0 - 0xd5e394
  MARK_25 (rx) : ORIGIN = 0xd5e3c0, LENGTH = 0xd5e3ec - 0xd5e3c0
  MARK_26 (rx) : ORIGIN = 0xd5e3ec, LENGTH = 0xd5e418 - 0xd5e3ec
  MARK_27 (rx) : ORIGIN = 0xd5e418, LENGTH = 0xd5e444 - 0xd5e418
  MARK_19 (rx) : ORIGIN = 0xd5e444, LENGTH = 0xd5e474 - 0xd5e444
  MARK_28 (rx) : ORIGIN = 0xd5e474, LENGTH = 0xd5e4a0 - 0xd5e474
  MARK_29 (rx) : ORIGIN = 0xd5e4a0, LENGTH = 0xd5e50c - 0xd5e4a0
  MARK_30 (rx) : ORIGIN = 0xd5e50c, LENGTH = 0xd5e538 - 0xd5e50c
  MARK_LAST_30 (rx) : ORIGIN = 0xd5e538, LENGTH = 0xd5e564 - 0xd5e538
  SHARED (rx) : ORIGIN = 0x693df8, LENGTH = 0x6942e4 - 0x693df8
}

SECTIONS
{
  .panics : { *(.text.*panicking*) } > SHARED
  .pack_0 : { KEEP(*(.text.xm1_image_parameters_pack_0)) } > PACK_0
  .pack_1 : { KEEP(*(.text.xm1_image_parameters_pack_1)) } > PACK_1
  .pack_2 : { KEEP(*(.text.xm1_image_parameters_pack_2)) } > PACK_2
  .pack_3 : { KEEP(*(.text.xm1_image_parameters_pack_3)) } > PACK_3
  .pack_4 : { KEEP(*(.text.xm1_image_parameters_pack_4)) } > PACK_4
  .pack_5 : { KEEP(*(.text.xm1_image_parameters_pack_5)) } > PACK_5
  .pack_6 : { KEEP(*(.text.xm1_image_parameters_pack_6)) } > PACK_6
  .pack_7 : { KEEP(*(.text.xm1_image_parameters_pack_7)) } > PACK_7
  .pack_8 : { KEEP(*(.text.xm1_image_parameters_pack_8)) } > PACK_8
  .pack_9 : { KEEP(*(.text.xm1_image_parameters_pack_9)) } > PACK_9
  .pack_10 : { KEEP(*(.text.xm1_image_parameters_pack_10)) } > PACK_10
  .pack_11 : { KEEP(*(.text.xm1_image_parameters_pack_11)) } > PACK_11
  .pack_12 : { KEEP(*(.text.xm1_image_parameters_pack_12)) } > PACK_12
  .pack_13 : { KEEP(*(.text.xm1_image_parameters_pack_13)) } > PACK_13
  .pack_14 : { KEEP(*(.text.xm1_image_parameters_pack_14)) } > PACK_14
  .release_uses : { KEEP(*(.text.xm1_image_parameters_release_uses)) } > RELEASE_USES
  .release_parameters : { KEEP(*(.text.xm1_image_parameters_release_parameters)) } > RELEASE_PARAMETERS
  .choose_for : { KEEP(*(.text.xm1_image_parameters_choose_for)) } > CHOOSE_FOR
  .clear_done : { KEEP(*(.text.xm1_image_parameters_clear_done)) } > CLEAR_DONE
  .pack_done : { KEEP(*(.text.xm1_image_parameters_pack_done)) } > PACK_DONE
  .write_done : { KEEP(*(.text.xm1_image_parameters_write_done)) } > WRITE_DONE
  .mark_16 : { KEEP(*(.text.xm1_image_parameters_mark_16)) } > MARK_16
  .ask_first : { KEEP(*(.text.xm1_image_parameters_ask_first)) } > ASK_FIRST
  .mark_17 : { KEEP(*(.text.xm1_image_parameters_mark_17)) } > MARK_17
  .mark_18 : { KEEP(*(.text.xm1_image_parameters_mark_18)) } > MARK_18
  .mark_20 : { KEEP(*(.text.xm1_image_parameters_mark_20)) } > MARK_20
  .mark_21 : { KEEP(*(.text.xm1_image_parameters_mark_21)) } > MARK_21
  .mark_22 : { KEEP(*(.text.xm1_image_parameters_mark_22)) } > MARK_22
  .mark_23 : { KEEP(*(.text.xm1_image_parameters_mark_23)) } > MARK_23
  .mark_24 : { KEEP(*(.text.xm1_image_parameters_mark_24)) } > MARK_24
  .mark_25 : { KEEP(*(.text.xm1_image_parameters_mark_25)) } > MARK_25
  .mark_26 : { KEEP(*(.text.xm1_image_parameters_mark_26)) } > MARK_26
  .mark_27 : { KEEP(*(.text.xm1_image_parameters_mark_27)) } > MARK_27
  .mark_19 : { KEEP(*(.text.xm1_image_parameters_mark_19)) } > MARK_19
  .mark_28 : { KEEP(*(.text.xm1_image_parameters_mark_28)) } > MARK_28
  .mark_29 : { KEEP(*(.text.xm1_image_parameters_mark_29)) } > MARK_29
  .mark_30 : { KEEP(*(.text.xm1_image_parameters_mark_30)) } > MARK_30
  .mark_last_30 : { KEEP(*(.text.xm1_image_parameters_mark_last_30)) } > MARK_LAST_30
  .fields : { *(.rodata .rodata.*) } > PACK_13
  .pack : { *(.text.*6fields*) } > PACK_0
  .shared : { *(.text .text.* .rodata .rodata.*) } > SHARED
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > SHARED
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(xm1_image_parameters_pack_0 == 0x6913a8, "pack_0 moved")
ASSERT(xm1_image_parameters_pack_1 == 0x69191c, "pack_1 moved")
ASSERT(xm1_image_parameters_pack_2 == 0x691e28, "pack_2 moved")
ASSERT(xm1_image_parameters_pack_3 == 0x691f74, "pack_3 moved")
ASSERT(xm1_image_parameters_pack_4 == 0x692190, "pack_4 moved")
ASSERT(xm1_image_parameters_pack_5 == 0x6923d0, "pack_5 moved")
ASSERT(xm1_image_parameters_pack_6 == 0x6926e0, "pack_6 moved")
ASSERT(xm1_image_parameters_pack_7 == 0x692a88, "pack_7 moved")
ASSERT(xm1_image_parameters_pack_8 == 0x692b8c, "pack_8 moved")
ASSERT(xm1_image_parameters_pack_9 == 0x692ce8, "pack_9 moved")
ASSERT(xm1_image_parameters_pack_10 == 0x692e14, "pack_10 moved")
ASSERT(xm1_image_parameters_pack_11 == 0x69322c, "pack_11 moved")
ASSERT(xm1_image_parameters_pack_12 == 0x693390, "pack_12 moved")
ASSERT(xm1_image_parameters_pack_13 == 0x6934dc, "pack_13 moved")
ASSERT(xm1_image_parameters_pack_14 == 0x693aec, "pack_14 moved")
ASSERT(xm1_image_parameters_release_uses == 0xd5d268, "release_uses moved")
ASSERT(xm1_image_parameters_release_parameters == 0xd5d27c, "release_parameters moved")
ASSERT(xm1_image_parameters_choose_for == 0xd5dfd4, "choose_for moved")
ASSERT(xm1_image_parameters_clear_done == 0xd5e1b8, "clear_done moved")
ASSERT(xm1_image_parameters_pack_done == 0xd5e1d4, "pack_done moved")
ASSERT(xm1_image_parameters_write_done == 0xd5e1f4, "write_done moved")
ASSERT(xm1_image_parameters_mark_16 == 0xd5e208, "mark_16 moved")
ASSERT(xm1_image_parameters_ask_first == 0xd5e240, "ask_first moved")
ASSERT(xm1_image_parameters_mark_17 == 0xd5e258, "mark_17 moved")
ASSERT(xm1_image_parameters_mark_18 == 0xd5e284, "mark_18 moved")
ASSERT(xm1_image_parameters_mark_20 == 0xd5e2d4, "mark_20 moved")
ASSERT(xm1_image_parameters_mark_21 == 0xd5e310, "mark_21 moved")
ASSERT(xm1_image_parameters_mark_22 == 0xd5e33c, "mark_22 moved")
ASSERT(xm1_image_parameters_mark_23 == 0xd5e368, "mark_23 moved")
ASSERT(xm1_image_parameters_mark_24 == 0xd5e394, "mark_24 moved")
ASSERT(xm1_image_parameters_mark_25 == 0xd5e3c0, "mark_25 moved")
ASSERT(xm1_image_parameters_mark_26 == 0xd5e3ec, "mark_26 moved")
ASSERT(xm1_image_parameters_mark_27 == 0xd5e418, "mark_27 moved")
ASSERT(xm1_image_parameters_mark_19 == 0xd5e444, "mark_19 moved")
ASSERT(xm1_image_parameters_mark_28 == 0xd5e474, "mark_28 moved")
ASSERT(xm1_image_parameters_mark_29 == 0xd5e4a0, "mark_29 moved")
ASSERT(xm1_image_parameters_mark_30 == 0xd5e50c, "mark_30 moved")
ASSERT(xm1_image_parameters_mark_last_30 == 0xd5e538, "mark_last_30 moved")
ASSERT(SIZEOF(.panics) == 0, "a panic path")
ASSERT(SIZEOF(.forbidden) == 0, "writable data")
