/* The questions to the lens over stock's builders in `[0x6b9f30, 0x6bd9a0)`, each at its stock address. The builders between them belong to
   stock's lens service, but for the five whose place `SHARED` and `REST` take: only the lens data that `lens_data` replaces called them. */
ENTRY(xm1_lens_ask_721d)

xm1_lens_moves = 0x96b04c;
xm1_lens_current_task = 0x723cb8;
xm1_lens_send = 0x72503c;
xm1_lens_program_version = 0x6c6744;

MEMORY
{
  SHARED (rx) : ORIGIN = 0x6ba1b4, LENGTH = 0x6ba3d8 - 0x6ba1b4
  REST (rx) : ORIGIN = 0x6bb9e8, LENGTH = 0x6bbb14 - 0x6bb9e8
  ASK_725c (rx) : ORIGIN = 0x6b9f30, LENGTH = 0x6b9ffc - 0x6b9f30
  ASK_7254 (rx) : ORIGIN = 0x6ba3d8, LENGTH = 0x6ba44c - 0x6ba3d8
  ASK_7252 (rx) : ORIGIN = 0x6ba44c, LENGTH = 0x6ba4c0 - 0x6ba44c
  ASK_7202 (rx) : ORIGIN = 0x6ba648, LENGTH = 0x6ba6d4 - 0x6ba648
  ASK_7246 (rx) : ORIGIN = 0x6bad28, LENGTH = 0x6badc8 - 0x6bad28
  ASK_7242 (rx) : ORIGIN = 0x6bafa0, LENGTH = 0x6bb050 - 0x6bafa0
  ASK_7241 (rx) : ORIGIN = 0x6bb050, LENGTH = 0x6bb128 - 0x6bb050
  ASK_7240 (rx) : ORIGIN = 0x6bb128, LENGTH = 0x6bb1c8 - 0x6bb128
  ASK_723a (rx) : ORIGIN = 0x6bb53c, LENGTH = 0x6bb5c8 - 0x6bb53c
  ASK_722e (rx) : ORIGIN = 0x6bbdc0, LENGTH = 0x6bbe60 - 0x6bbdc0
  ASK_722d (rx) : ORIGIN = 0x6bbe60, LENGTH = 0x6bbf00 - 0x6bbe60
  ASK_722b (rx) : ORIGIN = 0x6bbfa0, LENGTH = 0x6bc050 - 0x6bbfa0
  ASK_722a (rx) : ORIGIN = 0x6bc050, LENGTH = 0x6bc0f8 - 0x6bc050
  ASK_7229 (rx) : ORIGIN = 0x6bc0f8, LENGTH = 0x6bc184 - 0x6bc0f8
  ASK_7228 (rx) : ORIGIN = 0x6bc184, LENGTH = 0x6bc224 - 0x6bc184
  ASK_7222 (rx) : ORIGIN = 0x6bc538, LENGTH = 0x6bc61c - 0x6bc538
  ASK_7221 (rx) : ORIGIN = 0x6bc61c, LENGTH = 0x6bc6a8 - 0x6bc61c
  ASK_721f (rx) : ORIGIN = 0x6bc798, LENGTH = 0x6bc838 - 0x6bc798
  ASK_721e (rx) : ORIGIN = 0x6bc838, LENGTH = 0x6bc8d8 - 0x6bc838
  ASK_721d (rx) : ORIGIN = 0x6bc8d8, LENGTH = 0x6bca18 - 0x6bc8d8
  ASK_721a (rx) : ORIGIN = 0x6bca18, LENGTH = 0x6bcaa4 - 0x6bca18
  ASK_7218 (rx) : ORIGIN = 0x6bcb44, LENGTH = 0x6bcbec - 0x6bcb44
  ASK_7217 (rx) : ORIGIN = 0x6bcbec, LENGTH = 0x6bcc78 - 0x6bcbec
  ASK_7216 (rx) : ORIGIN = 0x6bcc78, LENGTH = 0x6bcd04 - 0x6bcc78
  ASK_7215 (rx) : ORIGIN = 0x6bcd04, LENGTH = 0x6bcd90 - 0x6bcd04
  ASK_7214 (rx) : ORIGIN = 0x6bcd90, LENGTH = 0x6bce18 - 0x6bcd90
  ASK_7212 (rx) : ORIGIN = 0x6bceb8, LENGTH = 0x6bcf44 - 0x6bceb8
  ASK_7211 (rx) : ORIGIN = 0x6bcf44, LENGTH = 0x6bcfd0 - 0x6bcf44
  ASK_7210 (rx) : ORIGIN = 0x6bcfd0, LENGTH = 0x6bd088 - 0x6bcfd0
  ASK_720f (rx) : ORIGIN = 0x6bd088, LENGTH = 0x6bd140 - 0x6bd088
  ASK_720e (rx) : ORIGIN = 0x6bd140, LENGTH = 0x6bd1f8 - 0x6bd140
  ASK_720d (rx) : ORIGIN = 0x6bd1f8, LENGTH = 0x6bd2a8 - 0x6bd1f8
  ASK_720c (rx) : ORIGIN = 0x6bd2a8, LENGTH = 0x6bd334 - 0x6bd2a8
  ASK_7209 (rx) : ORIGIN = 0x6bd45c, LENGTH = 0x6bd4e8 - 0x6bd45c
  ASK_7208 (rx) : ORIGIN = 0x6bd4e8, LENGTH = 0x6bd5b4 - 0x6bd4e8
  ASK_7207 (rx) : ORIGIN = 0x6bd5b4, LENGTH = 0x6bd680 - 0x6bd5b4
  ASK_7206 (rx) : ORIGIN = 0x6bd680, LENGTH = 0x6bd71c - 0x6bd680
  ASK_7205 (rx) : ORIGIN = 0x6bd71c, LENGTH = 0x6bd7b8 - 0x6bd71c
  ASK_7201 (rx) : ORIGIN = 0x6bd8d0, LENGTH = 0x6bd934 - 0x6bd8d0
  ASK_7200 (rx) : ORIGIN = 0x6bd934, LENGTH = 0x6bd9a0 - 0x6bd934
}

SECTIONS
{
  .ask_725c : { KEEP(*(.text.xm1_lens_ask_725c)) *(.text.*8announce*) } > ASK_725c
  .ask_7254 : { KEEP(*(.text.xm1_lens_ask_7254)) } > ASK_7254
  .ask_7252 : { KEEP(*(.text.xm1_lens_ask_7252)) } > ASK_7252
  .ask_7202 : { KEEP(*(.text.xm1_lens_ask_7202)) } > ASK_7202
  .ask_7246 : { KEEP(*(.text.xm1_lens_ask_7246)) } > ASK_7246
  .ask_7242 : { KEEP(*(.text.xm1_lens_ask_7242)) } > ASK_7242
  .ask_7241 : { KEEP(*(.text.xm1_lens_ask_7241)) *(.text.*5never*) *(.text.*6refuse*) } > ASK_7241
  .ask_7240 : { KEEP(*(.text.xm1_lens_ask_7240)) } > ASK_7240
  .ask_723a : { KEEP(*(.text.xm1_lens_ask_723a)) } > ASK_723a
  .ask_722e : { KEEP(*(.text.xm1_lens_ask_722e)) } > ASK_722e
  .ask_722d : { KEEP(*(.text.xm1_lens_ask_722d)) } > ASK_722d
  .ask_722b : { KEEP(*(.text.xm1_lens_ask_722b)) } > ASK_722b
  .ask_722a : { KEEP(*(.text.xm1_lens_ask_722a)) } > ASK_722a
  .ask_7229 : { KEEP(*(.text.xm1_lens_ask_7229)) } > ASK_7229
  .ask_7228 : { KEEP(*(.text.xm1_lens_ask_7228)) } > ASK_7228
  .ask_7222 : { KEEP(*(.text.xm1_lens_ask_7222)) } > ASK_7222
  .ask_7221 : { KEEP(*(.text.xm1_lens_ask_7221)) } > ASK_7221
  .ask_721f : { KEEP(*(.text.xm1_lens_ask_721f)) } > ASK_721f
  .ask_721e : { KEEP(*(.text.xm1_lens_ask_721e)) } > ASK_721e
  .ask_721d : { KEEP(*(.text.xm1_lens_ask_721d)) *(.text.*8commands*) } > ASK_721d
  .ask_721a : { KEEP(*(.text.xm1_lens_ask_721a)) } > ASK_721a
  .ask_7218 : { KEEP(*(.text.xm1_lens_ask_7218)) } > ASK_7218
  .ask_7217 : { KEEP(*(.text.xm1_lens_ask_7217)) } > ASK_7217
  .ask_7216 : { KEEP(*(.text.xm1_lens_ask_7216)) } > ASK_7216
  .ask_7215 : { KEEP(*(.text.xm1_lens_ask_7215)) } > ASK_7215
  .ask_7214 : { KEEP(*(.text.xm1_lens_ask_7214)) } > ASK_7214
  .ask_7212 : { KEEP(*(.text.xm1_lens_ask_7212)) } > ASK_7212
  .ask_7211 : { KEEP(*(.text.xm1_lens_ask_7211)) } > ASK_7211
  .ask_7210 : { KEEP(*(.text.xm1_lens_ask_7210)) } > ASK_7210
  .ask_720f : { KEEP(*(.text.xm1_lens_ask_720f)) } > ASK_720f
  .ask_720e : { KEEP(*(.text.xm1_lens_ask_720e)) } > ASK_720e
  .ask_720d : { KEEP(*(.text.xm1_lens_ask_720d)) } > ASK_720d
  .ask_720c : { KEEP(*(.text.xm1_lens_ask_720c)) } > ASK_720c
  .ask_7209 : { KEEP(*(.text.xm1_lens_ask_7209)) } > ASK_7209
  .ask_7208 : { KEEP(*(.text.xm1_lens_ask_7208)) *(.text.*5stock5drive*) } > ASK_7208
  .ask_7207 : { KEEP(*(.text.xm1_lens_ask_7207)) } > ASK_7207
  .ask_7206 : { KEEP(*(.text.xm1_lens_ask_7206)) } > ASK_7206
  .ask_7205 : { KEEP(*(.text.xm1_lens_ask_7205)) } > ASK_7205
  .ask_7201 : { KEEP(*(.text.xm1_lens_ask_7201)) } > ASK_7201
  .ask_7200 : { KEEP(*(.text.xm1_lens_ask_7200)) } > ASK_7200
  .rest : { *(.text.*5stock4send*) *(.text.*5stock4page*) *(.text.*5stock3one*) } > REST
  .shared : { *(.text .text.* .rodata .rodata.*) } > SHARED
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > SHARED
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(xm1_lens_ask_725c == 0x6b9f30, "request 725c moved")
ASSERT(xm1_lens_ask_7254 == 0x6ba3d8, "request 7254 moved")
ASSERT(xm1_lens_ask_7252 == 0x6ba44c, "request 7252 moved")
ASSERT(xm1_lens_ask_7202 == 0x6ba648, "request 7202 moved")
ASSERT(xm1_lens_ask_7246 == 0x6bad28, "request 7246 moved")
ASSERT(xm1_lens_ask_7242 == 0x6bafa0, "request 7242 moved")
ASSERT(xm1_lens_ask_7241 == 0x6bb050, "request 7241 moved")
ASSERT(xm1_lens_ask_7240 == 0x6bb128, "request 7240 moved")
ASSERT(xm1_lens_ask_723a == 0x6bb53c, "request 723a moved")
ASSERT(xm1_lens_ask_722e == 0x6bbdc0, "request 722e moved")
ASSERT(xm1_lens_ask_722d == 0x6bbe60, "request 722d moved")
ASSERT(xm1_lens_ask_722b == 0x6bbfa0, "request 722b moved")
ASSERT(xm1_lens_ask_722a == 0x6bc050, "request 722a moved")
ASSERT(xm1_lens_ask_7229 == 0x6bc0f8, "request 7229 moved")
ASSERT(xm1_lens_ask_7228 == 0x6bc184, "request 7228 moved")
ASSERT(xm1_lens_ask_7222 == 0x6bc538, "request 7222 moved")
ASSERT(xm1_lens_ask_7221 == 0x6bc61c, "request 7221 moved")
ASSERT(xm1_lens_ask_721f == 0x6bc798, "request 721f moved")
ASSERT(xm1_lens_ask_721e == 0x6bc838, "request 721e moved")
ASSERT(xm1_lens_ask_721d == 0x6bc8d8, "request 721d moved")
ASSERT(xm1_lens_ask_721a == 0x6bca18, "request 721a moved")
ASSERT(xm1_lens_ask_7218 == 0x6bcb44, "request 7218 moved")
ASSERT(xm1_lens_ask_7217 == 0x6bcbec, "request 7217 moved")
ASSERT(xm1_lens_ask_7216 == 0x6bcc78, "request 7216 moved")
ASSERT(xm1_lens_ask_7215 == 0x6bcd04, "request 7215 moved")
ASSERT(xm1_lens_ask_7214 == 0x6bcd90, "request 7214 moved")
ASSERT(xm1_lens_ask_7212 == 0x6bceb8, "request 7212 moved")
ASSERT(xm1_lens_ask_7211 == 0x6bcf44, "request 7211 moved")
ASSERT(xm1_lens_ask_7210 == 0x6bcfd0, "request 7210 moved")
ASSERT(xm1_lens_ask_720f == 0x6bd088, "request 720f moved")
ASSERT(xm1_lens_ask_720e == 0x6bd140, "request 720e moved")
ASSERT(xm1_lens_ask_720d == 0x6bd1f8, "request 720d moved")
ASSERT(xm1_lens_ask_720c == 0x6bd2a8, "request 720c moved")
ASSERT(xm1_lens_ask_7209 == 0x6bd45c, "request 7209 moved")
ASSERT(xm1_lens_ask_7208 == 0x6bd4e8, "request 7208 moved")
ASSERT(xm1_lens_ask_7207 == 0x6bd5b4, "request 7207 moved")
ASSERT(xm1_lens_ask_7206 == 0x6bd680, "request 7206 moved")
ASSERT(xm1_lens_ask_7205 == 0x6bd71c, "request 7205 moved")
ASSERT(xm1_lens_ask_7201 == 0x6bd8d0, "request 7201 moved")
ASSERT(xm1_lens_ask_7200 == 0x6bd934, "request 7200 moved")
ASSERT(SIZEOF(.forbidden) == 0, "initialized or unplaced writable data")
