/* Exact QEMU9.0.2 sifive_e revb=on reset/XIP and DTIM map. */
ENTRY(__up_sdk_reset)
EXTERN(__up_sdk_reset __up_sdk_native32_owned_image_v1 __up_sdk_boot_v1)
MEMORY
{
  FLASH : ORIGIN = 0x20010000, LENGTH = 1M
  RAM   : ORIGIN = 0x80000000, LENGTH = 16K
}
SECTIONS
{
  .text :
  {
    . = ALIGN(4);
    KEEP(*(.up_sdk_start));
    KEEP(*(.up_sdk_entry_keep));
    *(.text .text.*);
    *(.rodata .rodata.* .srodata .srodata.*);
    *(.eh_frame .eh_frame_hdr);
    . = ALIGN(4);
  } > FLASH
  .ARM.extab : { *(.ARM.extab .ARM.extab.*) } > FLASH
  .ARM.exidx : { *(.ARM.exidx .ARM.exidx.*) } > FLASH
  .data :
  {
    . = ALIGN(4);
    __up_sdk_sdata = .;
    *(.data .data.* .sdata .sdata.* .data.rel.ro .data.rel.ro.* .got .got.*);
    . = ALIGN(4);
    __up_sdk_edata = .;
  } > RAM AT> FLASH
  __up_sdk_sidata = LOADADDR(.data);
  .bss (NOLOAD) :
  {
    . = ALIGN(4);
    __up_sdk_sbss = .;
    *(.bss .bss.* .sbss .sbss.*);
    *(COMMON);
    . = ALIGN(4);
    __up_sdk_ebss = .;
  } > RAM
  __up_sdk_stack_top = ORIGIN(RAM) + LENGTH(RAM);
  /* Reservation only. Final-image complete stack use must be qualified. */
  __up_sdk_stack_bytes = 9216;
  __up_sdk_stack_bottom = __up_sdk_stack_top - __up_sdk_stack_bytes;
  .up_sdk_stack __up_sdk_stack_bottom (NOLOAD) :
  {
    . += __up_sdk_stack_bytes;
  } > RAM
  /* Recognized competing startup/vector/trap/TLS/constructor sections reject link.
   * Normal text code cannot replace these strong symbol definitions without
   * a duplicate-symbol link failure. Exact ELF review remains mandatory.
   */
  .up_sdk_forbidden (NOLOAD) :
  {
    KEEP(*(.vector_table .vector_table.* .vectors .vectors.* .isr_vector .isr_vector.* .trap .trap.*));
    KEEP(*(.init .init.* .fini .fini.* .init_array .init_array.* .fini_array .fini_array.*));
    KEEP(*(.preinit_array .preinit_array.* .ctors .ctors.* .dtors .dtors.*));
    KEEP(*(.tdata .tdata.* .tbss .tbss.*));
  } > FLASH
  /DISCARD/ : { *(.comment .note .note.*); }
}
ASSERT(SIZEOF(.up_sdk_forbidden) == 0, "competing startup/vector/trap/TLS/constructor input refused");
ASSERT(DEFINED(__up_sdk_native32_owned_image_v1), "owned native32 image anchor missing");
ASSERT(DEFINED(__up_sdk_application_entry), "one SDK application entry required");
ASSERT(DEFINED(__up_sdk_boot_resources_v1), "static SDK boot resources required");
ASSERT(DEFINED(__up_sdk_boot_v1), "owned platform initialization entry required");
ASSERT(DEFINED(__up_sdk_terminal_startup), "terminal initialization-failure entry required");
ASSERT((__up_sdk_sdata % 4) == 0 && (__up_sdk_edata % 4) == 0, "data alignment");
ASSERT((__up_sdk_sbss % 4) == 0 && (__up_sdk_ebss % 4) == 0, "bss alignment");
ASSERT((__up_sdk_sidata % 4) == 0, "data load alignment");
ASSERT(__up_sdk_sidata + SIZEOF(.data) <= ORIGIN(FLASH) + LENGTH(FLASH), "data load outside code bank");
ASSERT(__up_sdk_ebss <= __up_sdk_stack_bottom, "owned static storage overlaps reserved stack");
ASSERT(__up_sdk_stack_bytes > 0 && (__up_sdk_stack_bytes % 16) == 0, "nonempty aligned stack reservation");
ASSERT(__up_sdk_stack_bytes <= LENGTH(RAM), "stack reservation exceeds actual RAM");
ASSERT(__up_sdk_stack_bottom >= ORIGIN(RAM), "stack bottom outside RAM");
ASSERT((__up_sdk_stack_top % 16) == 0 && (__up_sdk_stack_bottom % 16) == 0, "stack alignment");
ASSERT(ADDR(.up_sdk_stack) == __up_sdk_stack_bottom && SIZEOF(.up_sdk_stack) == __up_sdk_stack_bytes, "actual stack extent mismatch");
ASSERT(ADDR(.data) >= ORIGIN(RAM) && __up_sdk_edata <= __up_sdk_sbss, "data/bss layout");
ASSERT(__up_sdk_ebss <= ORIGIN(RAM) + LENGTH(RAM), "static storage outside actual RAM");
/* RISC-V global-pointer relaxation is disabled while initializing gp.
 * This symbol keeps any small-data addressing within the standard ABI model. */
__global_pointer$ = __up_sdk_sdata + 0x800;
ASSERT(__up_sdk_reset == ORIGIN(FLASH), "reset must match Rev B boot ROM jump");
ASSERT((__up_sdk_terminal_trap % 4) == 0, "direct mtvec alignment");
ASSERT(DEFINED(__up_sdk_terminal_trap), "terminal machine trap required");

ASSERT(DEFINED(__up_sdk_interrupt_trap), "owned returning interrupt dispatcher required");
ASSERT(DEFINED(__up_sdk_software_interrupt_v1), "owned software-interrupt body required");
ASSERT(DEFINED(__up_sdk_timer_interrupt_v1), "owned timer-interrupt body required");
ASSERT((__up_sdk_interrupt_trap % 4) == 0, "returning direct mtvec alignment");
ASSERT(DEFINED(__up_sdk_delivery_trampoline), "owned thread-mode delivery trampoline required");
ASSERT(DEFINED(__up_sdk_delivery_begin_v1) && DEFINED(__up_sdk_delivery_run_v1) && DEFINED(__up_sdk_delivery_continue_v1), "owned delivery bridges required");
