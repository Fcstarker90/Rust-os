/* NT OS kernel image: higher-half linked at 0xFFFFFFFF80000000.
   The bootloader ignores p_paddr and loads by delta from the lowest
   PT_LOAD vaddr (see crates/bootinfo elf64_load_plan), then the kernel
   switches to these virtual addresses itself in _start (M1). */
OUTPUT_ARCH(i386:x86-64)
ENTRY(_start)

SECTIONS
{
  . = 0xFFFFFFFF80000000;

  .text : ALIGN(4096) {
    *(.text._start)
    *(.text .text.*)
  }

  . = ALIGN(4096);
  .rodata : {
    *(.rodata .rodata.*)
  }

  . = ALIGN(4096);
  .data : {
    *(.data .data.*)
    *(.sdata .sdata.*)
  }

  . = ALIGN(4096);
  .bss : {
    *(.bss .bss.*)
    *(COMMON)
  }

  /* Section VA boundaries for the M3 early W^X paging in _start. */
  __kernel_rodata_start = ADDR(.rodata);
  __kernel_data_start = ADDR(.data);

  /DISCARD/ : {
    *(.comment)
    *(.note*)
    *(.eh_frame*)
    *(.eh_frame_hdr)
  }
}
