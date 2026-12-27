#ifndef DUNIT_ARM64_FREESTANDING_H
#define DUNIT_ARM64_FREESTANDING_H

/*
 * Experimental compiler-only C entry kit for the existing PRIVATE AArch64
 * static-app fixture ABI. No libc, TLS, scheduler or production ARM contract.
 * Do not use the interface to infer support for other native syscalls.
 */
#include <stddef.h>
#include <stdint.h>

#if !defined(__aarch64__)
#error "This private startup kit targets AArch64"
#endif
#if __SIZEOF_LONG__ != 8 || __SIZEOF_POINTER__ != 8
#error "This kit requires AAPCS64 LP64"
#endif

struct dunit_arm64_boot {
    int argc;
    char *const *argv;
    char *const *envp;
    uintptr_t initial_sp;
};

/* Application-supplied entry point. Returning calls the native Exit service. */
int dunit_arm64_main(const struct dunit_arm64_boot *boot);

/* Untranslated native results: nonnegative counts/address or negative errno. */
long dunit_arm64_read(unsigned fd, void *buffer, size_t count);
long dunit_arm64_write(unsigned fd, const void *buffer, size_t count);
long dunit_arm64_map_rw(size_t bytes);
_Noreturn void dunit_arm64_exit(int status);

/*
 * Deliberately small monotonic arena, not malloc/free. The private test kernel
 * owns the lifetime of the anonymous RW mapping and retires it at process exit.
 * Initializing twice or discarding a live arena does not release its mapping.
 */
struct dunit_arm64_arena {
    unsigned char *base;
    size_t capacity;
    size_t used;
};
long dunit_arm64_arena_init(struct dunit_arm64_arena *arena, size_t minimum);
void *dunit_arm64_arena_alloc(struct dunit_arm64_arena *arena, size_t bytes,
                             size_t alignment);
#endif
