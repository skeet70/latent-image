/* K6 loader A: the own-first slots and global-lock roots and helpers in their stock extents, one output section per
   contiguous run, and the counting wrappers in K2's retired pool-allocate run [0x411d0,0x412bc). 0x411cc keeps K2's
   +0x170 veneer and 0x427b8 the stock core-identity leaf. */
ENTRY(xm1_rtos_own_first_slot_60)

MEMORY {
  masks (rx) : ORIGIN = 0x41140, LENGTH = 0x8c
  wrappers (rx) : ORIGIN = 0x411d0, LENGTH = 0x150
  lock_helpers (rx) : ORIGIN = 0x427d4, LENGTH = 0x5c
  slot_60 (rx) : ORIGIN = 0x47540, LENGTH = 0x40
  time (rx) : ORIGIN = 0x4bd4c, LENGTH = 0xf0
  task_ids (rx) : ORIGIN = 0x4c620, LENGTH = 0x11c
  cpu_lock (rx) : ORIGIN = 0x4c8ac, LENGTH = 0x130
  senses (rx) : ORIGIN = 0x4cbd8, LENGTH = 0xbc
}

SECTIONS {
  .masks : {
    KEEP(*(.text.slot_164))
    __slot_164_end = .;
    . = 0x41164; KEEP(*(.text.slot_168))
    __slot_168_end = .;
    . = 0x4118c; KEEP(*(.text.slot_16c)) KEEP(*(.text.slot_16c_body))
    __slot_16c_end = .;
    . = 0x411cc;
  } > masks =0xf000f0e7
  .wrappers : {
    KEEP(*(.text.k6_core_index))
    KEEP(*(.text.k6_wrap_148)) KEEP(*(.text.k6_wrap_16c))
    KEEP(*(.text.k6_release_control))
    __k6_wrappers_end = .;
    . = 0x412bc; KEEP(*(.text.slot_1618))
    __slot_1618_end = .;
    . = 0x412cc; KEEP(*(.text.global_lock_try))
    __lock_try_end = .;
    . = 0x412e8; KEEP(*(.text.global_lock_release))
    __lock_release_end = .;
    . = 0x41304; KEEP(*(.text.global_lock_observe))
    __lock_observe_end = .;
    . = 0x41320;
  } > wrappers =0xf000f0e7
  .lock_helpers : {
    KEEP(*(.text.global_lock_helper_try))
    __helper_try_end = .;
    . = 0x427fc; KEEP(*(.text.global_lock_helper_release))
    __helper_release_end = .;
    . = 0x42828; KEEP(*(.text.global_lock_helper_observe))
    __helper_observe_end = .;
    . = 0x42830;
  } > lock_helpers =0xf000f0e7
  .slot_60 : {
    KEEP(*(.text.slot_60))
    __slot_60_end = .;
    . = 0x47580;
  } > slot_60 =0xf000f0e7
  .time : {
    KEEP(*(.text.slot_fc))
    __slot_fc_end = .;
    . = 0x4bdc4; KEEP(*(.text.slot_100))
    __slot_100_end = .;
    . = 0x4be3c;
  } > time =0xf000f0e7
  .task_ids : {
    KEEP(*(.text.slot_128))
    __slot_128_end = .;
    . = 0x4c6a8; KEEP(*(.text.slot_12c))
    __slot_12c_end = .;
    . = 0x4c73c;
  } > task_ids =0xf000f0e7
  .cpu_lock : {
    KEEP(*(.text.slot_130))
    __slot_130_end = .;
    . = 0x4c8f8; KEEP(*(.text.slot_134))
    __slot_134_end = .;
    . = 0x4c944; KEEP(*(.text.slot_138))
    __slot_138_end = .;
    . = 0x4c990; KEEP(*(.text.slot_13c))
    __slot_13c_end = .;
    . = 0x4c9dc;
  } > cpu_lock =0xf000f0e7
  .senses : {
    KEEP(*(.text.slot_148)) KEEP(*(.text.slot_148_body))
    __slot_148_end = .;
    . = 0x4cc00; KEEP(*(.text.slot_14c))
    __slot_14c_end = .;
    . = 0x4cc1c; KEEP(*(.text.slot_150))
    __slot_150_end = .;
    . = 0x4cc44; KEEP(*(.text.slot_154))
    __slot_154_end = .;
    . = 0x4cc94;
  } > senses =0xf000f0e7
  .forbidden (NOLOAD) : { *(.text .text.* .rodata .rodata.* .data .data.* .bss .bss.* COMMON) } > slot_60
  .ARM.attributes 0 : { *(.ARM.attributes) }
  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx .ARM.exidx.* .ARM.extab .ARM.extab.* .comment .note .note.*) }
}

ASSERT(xm1_rtos_own_first_slot_164 == 0x41140 && __slot_164_end <= 0x41164, "+0x164 leaves its stock extent")
ASSERT(xm1_rtos_own_first_slot_168 == 0x41164 && __slot_168_end <= 0x4118c, "+0x168 leaves its stock extent")
ASSERT(xm1_rtos_own_first_slot_16c == 0x4118c && __slot_16c_end <= 0x411cc, "+0x16c leaves its stock extent")
ASSERT(__k6_wrappers_end <= 0x412bc, "the counting wrappers leave K2's retired run")
ASSERT(xm1_rtos_own_first_slot_1618 == 0x412bc && __slot_1618_end <= 0x412cc, "+0x1618 leaves its stock extent")
ASSERT(xm1_rtos_global_lock_try == 0x412cc && __lock_try_end <= 0x412e8, "+0x161c leaves its stock extent")
ASSERT(xm1_rtos_global_lock_release == 0x412e8 && __lock_release_end <= 0x41304, "+0x1620 leaves its stock extent")
ASSERT(xm1_rtos_global_lock_observe == 0x41304 && __lock_observe_end <= 0x41320, "+0x1624 leaves its stock extent")
ASSERT(helper_try == 0x427d4 && __helper_try_end <= 0x427fc, "try helper leaves its stock extent")
ASSERT(helper_release == 0x427fc && __helper_release_end <= 0x42828, "release helper leaves its stock extent")
ASSERT(helper_observe == 0x42828 && __helper_observe_end <= 0x42830, "observe helper leaves its stock extent")
ASSERT(xm1_rtos_own_first_slot_60 == 0x47540 && __slot_60_end <= 0x47580, "+0x60 leaves its stock extent")
ASSERT(xm1_rtos_own_first_slot_fc == 0x4bd4c && __slot_fc_end <= 0x4bdc4, "+0xfc leaves its stock extent")
ASSERT(xm1_rtos_own_first_slot_100 == 0x4bdc4 && __slot_100_end <= 0x4be3c, "+0x100 leaves its stock extent")
ASSERT(xm1_rtos_own_first_slot_128 == 0x4c620 && __slot_128_end <= 0x4c6a8, "+0x128 leaves its stock extent")
ASSERT(xm1_rtos_own_first_slot_12c == 0x4c6a8 && __slot_12c_end <= 0x4c73c, "+0x12c leaves its stock extent")
ASSERT(xm1_rtos_own_first_slot_130 == 0x4c8ac && __slot_130_end <= 0x4c8f8, "+0x130 leaves its stock extent")
ASSERT(xm1_rtos_own_first_slot_134 == 0x4c8f8 && __slot_134_end <= 0x4c944, "+0x134 leaves its stock extent")
ASSERT(xm1_rtos_own_first_slot_138 == 0x4c944 && __slot_138_end <= 0x4c990, "+0x138 leaves its stock extent")
ASSERT(xm1_rtos_own_first_slot_13c == 0x4c990 && __slot_13c_end <= 0x4c9dc, "+0x13c leaves its stock extent")
ASSERT(xm1_rtos_own_first_slot_148 == 0x4cbd8 && __slot_148_end <= 0x4cc00, "+0x148 leaves its stock extent")
ASSERT(xm1_rtos_own_first_slot_14c == 0x4cc00 && __slot_14c_end <= 0x4cc1c, "+0x14c leaves its stock extent")
ASSERT(xm1_rtos_own_first_slot_150 == 0x4cc1c && __slot_150_end <= 0x4cc44, "+0x150 leaves its stock extent")
ASSERT(xm1_rtos_own_first_slot_154 == 0x4cc44 && __slot_154_end <= 0x4cc94, "+0x154 leaves its stock extent")
ASSERT(SIZEOF(.forbidden) == 0, "unplaced code, rodata or writable data")
