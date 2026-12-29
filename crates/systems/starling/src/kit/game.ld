/* Memory of a Starling-16 game in C */
OUTPUT_ARCH(m68k)
MEMORY
{
  rom (rx) : ORIGIN = 0x010000, LENGTH = 0x30000
  /* The library has the rest of the RAM. It keeps texts behind the variables. */
  ram (rw) : ORIGIN = 0xFC0000, LENGTH = 0x2C000
}
INCLUDE library.ld
SECTIONS
{
  .text : { KEEP(*(.head)) *(.text .text.*) code_end = .; *(.rodata .rodata.*) . = ALIGN(4); } > rom
  .data : { data_start = .; *(.data .data.*) . = ALIGN(4); data_end = .; } > ram AT > rom
  .bss (NOLOAD) : { *(.bss .bss.* COMMON) . = ALIGN(4); heap = .; } > ram
  data_from = LOADADDR(.data);
  data_words = (data_end - data_start) / 2;
  /DISCARD/ : { *(.comment) *(.eh_frame) *(.note*) }
}
