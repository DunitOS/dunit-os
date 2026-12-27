/* Bounded private native ELF: 4 KiB aligned RX and separate RW LOADs. */
ENTRY(_start)
PHDRS {
    headers PT_PHDR PHDRS;
    text PT_LOAD FILEHDR PHDRS FLAGS(5);
    data PT_LOAD FLAGS(6);
    stack PT_GNU_STACK FLAGS(6);
}
SECTIONS {
    . = 0x200000 + SIZEOF_HEADERS;
    .text : { KEEP(*(.text._start)) *(.text*) *(.rodata*) } :text
    . = ALIGN(0x1000);
    /* BYTE makes this LOAD nonempty even for a stack-only C application. */
    .data : { BYTE(0) *(.data*) } :data
    .bss (NOLOAD) : { *(.bss*) *(COMMON) } :data
    /DISCARD/ : { *(.comment*) *(.note*) *(.eh_frame*) }
}
