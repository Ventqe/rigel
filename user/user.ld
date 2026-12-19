/* Linker script for Aegis user programs (milestone 12).
 *
 * Programs are static x86_64 ELF64 executables linked at 0x40000000.
 * There are two page-aligned PT_LOAD segments:
 *   text: read + execute  (FLAGS 5)
 *   data: read + write    (FLAGS 6)
 * No segment is ever both writable and executable.
 */
ENTRY(_start)

PHDRS
{
    text PT_LOAD FLAGS(5); /* PF_R | PF_X */
    data PT_LOAD FLAGS(6); /* PF_R | PF_W */
}

SECTIONS
{
    . = 0x40000000;
    .text : {
        *(.text .text.*)
    } :text
    .rodata : {
        *(.rodata .rodata.*)
    } :text
    .eh_frame : {
        KEEP(*(.eh_frame))
    } :text

    . = ALIGN(0x1000);
    .data : {
        *(.data .data.* .sdata .sdata.*)
        *(.got .got.*)
    } :data
    .bss : {
        *(.bss .bss.* .sbss .sbss.* COMMON)
    } :data

    /DISCARD/ : {
        *(.comment)
        *(.note .note.*)
        *(.gnu .gnu.*)
        *(.eh_frame_hdr)
    }
}
