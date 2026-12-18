ENTRY(xm1_root_task)
INCLUDE root-services.ld
SECTIONS
{
  . = 0x69d160;
  __root_task_start = .;
  .text : { KEEP(*(.text.xm1_root_task)) *(.text*) }
  .rodata : { *(.rodata*) }
  .data : { *(.data*) *(.sdata*) *(.got*) *(.tdata*) *(.preinit_array*) *(.init_array*) *(.fini_array*) *(.ctors*) *(.dtors*) }
  .bss : { *(.bss*) *(.sbss*) *(.tbss*) *(COMMON) }
  __root_task_end = .;
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.note*) *(.comment*) }
}
ASSERT(SIZEOF(.data) == 0 && SIZEOF(.bss) == 0, "root task has writable sections")
ASSERT(SIZEOF(.rodata) == 0, "root task has external data")
ASSERT(__root_task_start == 0x69d160 && xm1_root_task == __root_task_start, "root task entry moved")
ASSERT(__root_task_end > __root_task_start && __root_task_end <= 0x69d2b4, "root task exceeds its 340-byte carrier")
ASSERT((__root_task_end & 3) == 0, "root task code extent is not A32 aligned")
