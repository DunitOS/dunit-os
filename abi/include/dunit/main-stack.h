#ifndef DUNIT_MAIN_STACK_H
#define DUNIT_MAIN_STACK_H

#include <stdint.h>

#define DUNIT_MAIN_STACK_DEFAULT (64u * 1024u)
#define DUNIT_MAIN_STACK_MAX (1024u * 1024u)
#define DUNIT_MAIN_STACK_PAGE 4096u
#define DUNIT_MAIN_STACK_NOTE_TYPE UINT32_C(0x4453544b)
#define DUNIT_AT_STACK_VERSION UINT32_C(0x44550000)
#define DUNIT_AT_STACK_BASE UINT32_C(0x44550001)
#define DUNIT_AT_STACK_SIZE UINT32_C(0x44550002)
#define DUNIT_AT_STACK_GUARD UINT32_C(0x44550003)
#define DUNIT_MAIN_STACK_VERSION 1u

#if defined(__cplusplus)
#define DUNIT_STACK_STATIC_ASSERT(c, msg) static_assert(c, msg)
#else
#define DUNIT_STACK_STATIC_ASSERT(c, msg) _Static_assert(c, msg)
#endif
/* ELF64 little-endian v1 note: name and descriptor aligned to 4 bytes.
 * This is independent of PT_GNU_STACK's worker-stack hint/permission flags.
 * No format conversion or fallback to constructor-time stack resizing. */
struct __attribute__((packed, aligned(4))) dunit_main_stack_note_v1 {
    uint32_t namesz, descsz, type;
    unsigned char name[8];
    uint32_t version, reserved;
    uint64_t bytes;
};
DUNIT_STACK_STATIC_ASSERT(sizeof(struct dunit_main_stack_note_v1) == 36,
                          "Dunit v1 stack note size must be exact");
/* Place exactly once at file scope in the application's main executable,
 * not in a shared library, interpreter or reusable static library. The
 * qualified compiler/linker must preserve this note in one PT_NOTE.
 * Kernel validation is authoritative; this check is SDK ergonomics only. */
#define DUNIT_REQUEST_MAIN_STACK_BYTES(n) \
    DUNIT_STACK_STATIC_ASSERT((n) >= DUNIT_MAIN_STACK_DEFAULT && \
        (n) <= DUNIT_MAIN_STACK_MAX && (n) % DUNIT_MAIN_STACK_PAGE == 0, \
        "Dunit main stack must be page-aligned 64KiB..1MiB"); \
    static const struct dunit_main_stack_note_v1 dunit_stack_request \
    __attribute__((section(".note.dunit.stack"), aligned(4), used, retain)) = { \
        6, 16, DUNIT_MAIN_STACK_NOTE_TYPE, {'D','U','N','I','T',0,0,0}, \
        DUNIT_MAIN_STACK_VERSION, 0, (uint64_t)(n) \
    }

#endif
