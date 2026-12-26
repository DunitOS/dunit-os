ENTRY(_start)

PHDRS {
    text     PT_LOAD FLAGS((1 << 0) | (1 << 2));
    rodata   PT_LOAD FLAGS((1 << 2));
    data     PT_LOAD FLAGS((1 << 1) | (1 << 2));
}

SECTIONS {
    . = 0xFFFFFFFF80000000;

    .text : ALIGN(4K) {
        KEEP(*(.limine_requests_start_marker))
        KEEP(*(.limine_requests))
        KEEP(*(.limine_requests_end_marker))
        *(.text .text.*)
    } :text

    . = ALIGN(4K);

    /* Optional private AP-only pure Rust service. Dedicated RX page,
       no adjacent general kernel text, absent inputs when feature off. */
    .arm_secondary_compute : ALIGN(4K) {
        PROVIDE_HIDDEN(__arm_secondary_compute_start = .);
        KEEP(*(.arm_secondary_compute))
        PROVIDE_HIDDEN(__arm_secondary_compute_end = .);
    } :text
    ASSERT(SIZEOF(.arm_secondary_compute) <= 4096,
           "AP compute service must fit one RX page")

    . = ALIGN(4K);

    /* Private AP-owned exception entry/vector page; no adjacent kernel text. */
    .arm_secondary_el0 : ALIGN(4K) {
        KEEP(*(.arm_secondary_el0))
    } :text
    ASSERT(SIZEOF(.arm_secondary_el0) <= 4096,
           "AP EL0 entry/vector must fit one RX page")
    . = ALIGN(4K);

    .arm_secondary_el0_timer : ALIGN(4K) {
        KEEP(*(.arm_secondary_el0_timer))
    } :text
    ASSERT(SIZEOF(.arm_secondary_el0_timer) <= 4096,
           "AP EL0 timer entry/vector must fit one RX page")
    . = ALIGN(4K);

    .arm_secondary_el0_alt : ALIGN(4K) {
        KEEP(*(.arm_secondary_el0_alt))
    } :text
    ASSERT(SIZEOF(.arm_secondary_el0_alt) <= 8192,
           "AP two-root entry/vector must fit two RX pages")
    . = ALIGN(4K);

    .rodata : ALIGN(4K) {
        *(.rodata .rodata.*)
    } :rodata

    . = ALIGN(4K);

    .data : ALIGN(4K) {
        *(.data .data.*)
        *(.got .got.*)
    } :data

    .bss (NOLOAD) : ALIGN(4K) {
        *(COMMON)
        *(.bss .bss.*)
    } :data
}
