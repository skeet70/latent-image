/* The flash charger (`src/target.rs`) between K10's bank (k10-a.ld) and the fault path (witness-off.ld). */
ENTRY(xm1_charger_entries)

MEMORY
{
  CODE (rx) : ORIGIN = 0xb27180, LENGTH = 0x680
}

/* Stock's pulse timer services and its wait. */
stock_pulse_take = 0x64fbc4;
stock_pulse_program = 0x650738;
stock_pulse_stop = 0x652b90;
stock_pulse_free = 0x64fcc0;
stock_wait = 0x723ce8;

SECTIONS
{
  .code :
  {
    KEEP(*(.text.xm1_charger_entries))
    *(.text .text.*)
    *(.rodata .rodata.*)
    . = ALIGN(4);
  } > CODE
  .forbidden (NOLOAD) : { *(.data .data.* .bss .bss.* COMMON) } > CODE

  .symtab 0 : { *(.symtab) }
  .shstrtab 0 : { *(.shstrtab) }
  .strtab 0 : { *(.strtab) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.comment) *(.debug*) }
}

ASSERT(xm1_charger_entries == 0xb27180 && xm1_charger_tick_tail == 0xb27190, "an entry moved")
ASSERT(SIZEOF(.forbidden) == 0, "writable data present")
