/* The ADC's start and reader over stock's bodies in `[0x649070, 0x649624)`, each entry's body at its stock address, and their
   state in stock's `[0x943248, 0x943250)`. */
ENTRY(xm1_adc_start)

xm1_adc_delay = 0x723ffc;
xm1_adc_milliseconds = 0x69bdc0;
xm1_adc_report = 0x726c74;

MEMORY
{
  CLEAR (rx) : ORIGIN = 0x649070, LENGTH = 0x6490dc - 0x649070
  START (rx) : ORIGIN = 0x6490dc, LENGTH = 0x6495b8 - 0x6490dc
  READ (rx) : ORIGIN = 0x6495b8, LENGTH = 0x649624 - 0x6495b8
  STATE (rw) : ORIGIN = 0x943248, LENGTH = 8
}

SECTIONS
{
  .clear : { KEEP(*(.text.xm1_adc_clear)) } > CLEAR
  .read : { KEEP(*(.text.xm1_adc_read)) } > READ
  .start : { KEEP(*(.text.xm1_adc_start)) } > START
  .shared : { *(.text .text.* .rodata .rodata.*) } > START
  .state (NOLOAD) : { *(.bss.*STATE*) } > STATE
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > START
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(xm1_adc_clear == 0x649070, "clear moved")
ASSERT(xm1_adc_start == 0x6490dc, "start moved")
ASSERT(xm1_adc_read == 0x6495b8, "read moved")
ASSERT(SIZEOF(.forbidden) == 0, "initialized or unplaced writable data")
