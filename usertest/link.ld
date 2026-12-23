/* Freestanding ring-3 test binary: code at 0x1000_0000, no headers
   needed beyond PT_LOAD segments the kernel maps verbatim. */
OUTPUT_FORMAT(elf64-x86-64)
ENTRY(_start)
SECTIONS
{
  . = 0x100000000;
  .text : {
    *(.text.start)
    *(.text*)
    *(.rodata*)
  }
  .data : {
    *(.data*)
    *(.bss*)
  }
  /DISCARD/ : {
    *(.eh_frame)
    *(.comment)
    *(.note*)
  }
}
