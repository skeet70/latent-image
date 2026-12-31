ENTRY(xm1_refuse_search)
closed_service_result = 0xdba464;
SECTIONS {
  .at_dbd124 0xdbd124 : { KEEP(*(.entry.dbd124)) }
  .at_dbd404 0xdbd404 : { KEEP(*(.entry.dbd404)) }
  .at_dbd458 0xdbd458 : { KEEP(*(.entry.dbd458)) }
  .at_dbd5e8 0xdbd5e8 : { KEEP(*(.entry.dbd5e8)) }
  .at_dbd7b8 0xdbd7b8 : { KEEP(*(.entry.dbd7b8)) }
  .at_dbd8bc 0xdbd8bc : { KEEP(*(.entry.dbd8bc)) }
  .at_dbdc7c 0xdbdc7c : { KEEP(*(.entry.dbdc7c)) }
  .at_dbdfbc 0xdbdfbc : { KEEP(*(.entry.dbdfbc)) }
  .at_dbe0d0 0xdbe0d0 : { KEEP(*(.entry.dbe0d0)) }
  .at_1274640 0x1274640 : { KEEP(*(.entry.1274640)) }
  .at_127465c 0x127465c : { KEEP(*(.entry.127465c)) }
  .at_1274678 0x1274678 : { KEEP(*(.entry.1274678)) }
  .at_1274694 0x1274694 : { KEEP(*(.entry.1274694)) }
  .at_12746b0 0x12746b0 : { KEEP(*(.entry.12746b0)) }
  .at_12746cc 0x12746cc : { KEEP(*(.entry.12746cc)) }
  .at_12746e8 0x12746e8 : { KEEP(*(.entry.12746e8)) }
  .at_13eac20 0x13eac20 : { KEEP(*(.entry.13eac20)) }
  .at_13eacb0 0x13eacb0 : { KEEP(*(.entry.13eacb0)) }
  .at_13ead1c 0x13ead1c : { KEEP(*(.entry.13ead1c)) }
  .requests 0x13ead2c : { *(.text.xm1_refuse_search*) *(.text.xm1_refuse_network*) *(.rodata*) }
  .at_13eadf8 0x13eadf8 : { KEEP(*(.entry.13eadf8)) }
  .at_13eae64 0x13eae64 : { KEEP(*(.entry.13eae64)) }
  .at_13eaed0 0x13eaed0 : { KEEP(*(.entry.13eaed0)) }
  .at_13eaf3c 0x13eaf3c : { KEEP(*(.entry.13eaf3c)) }
  .at_13eafa8 0x13eafa8 : { KEEP(*(.entry.13eafa8)) }
  .at_13eb030 0x13eb030 : { KEEP(*(.entry.13eb030)) }
  .at_13eb09c 0x13eb09c : { KEEP(*(.entry.13eb09c)) }
  .at_13eb13c 0x13eb13c : { KEEP(*(.entry.13eb13c)) }
  .at_13eb1d8 0x13eb1d8 : { KEEP(*(.entry.13eb1d8)) }
  .at_13eb3e8 0x13eb3e8 : { KEEP(*(.entry.13eb3e8)) }
  .counts 0x13eb3f8 : { KEEP(*(.counts)) }
  .at_13eb4b4 0x13eb4b4 : { KEEP(*(.entry.13eb4b4)) }
  .at_13ed5fc 0x13ed5fc : { KEEP(*(.entry.13ed5fc)) }
  .at_13ed68c 0x13ed68c : { KEEP(*(.entry.13ed68c)) }
  .at_13ed7c4 0x13ed7c4 : { KEEP(*(.entry.13ed7c4)) }
  .at_13ed86c 0x13ed86c : { KEEP(*(.entry.13ed86c)) }
  .at_1406204 0x1406204 : { KEEP(*(.entry.1406204)) }
  .service 0x1406210 : { *(.text*) *(.rodata*) }
  .data : { *(.data*) *(.got*) }
  .bss : { *(.bss*) *(COMMON) }
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.eh_frame*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}
ASSERT(ADDR(.requests) + SIZEOF(.requests) <= 0x13eadf8, "the refusals leave the function they replace")
ASSERT(ADDR(.service) + SIZEOF(.service) <= 0x14062d0, "the service refusals leave the function they replace")
ASSERT(SIZEOF(.counts) == 24, "the counts are missing or grew")
ASSERT(SIZEOF(.data) == 0 && SIZEOF(.bss) == 0, "the unit has other writable statics")
