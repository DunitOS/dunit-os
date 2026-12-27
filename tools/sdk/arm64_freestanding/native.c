#include <dunit/arm64_freestanding.h>
#include <dunit/errno.h>
#include <dunit/syscall.h>

#define DUNIT_PAGE_SIZE 4096u
#define DUNIT_PRIVATE_RW_PROTECTION 3u
#define DUNIT_PRIVATE_ANONYMOUS_FLAGS 34u

static long call6(unsigned n, uintptr_t a0, uintptr_t a1, uintptr_t a2,
                  uintptr_t a3, uintptr_t a4, uintptr_t a5) {
    register uintptr_t x0 __asm__("x0") = a0;
    register uintptr_t x1 __asm__("x1") = a1;
    register uintptr_t x2 __asm__("x2") = a2;
    register uintptr_t x3 __asm__("x3") = a3;
    register uintptr_t x4 __asm__("x4") = a4;
    register uintptr_t x5 __asm__("x5") = a5;
    register uintptr_t x8 __asm__("x8") = n;
    __asm__ volatile ("svc #0" : "+r"(x0) :
                      "r"(x1), "r"(x2), "r"(x3), "r"(x4), "r"(x5), "r"(x8) :
                      "memory", "cc");
    return (long)x0;
}

long dunit_arm64_read(unsigned fd, void *buffer, size_t count) {
    return call6(SYS_READ, fd, (uintptr_t)buffer, count, 0, 0, 0);
}

long dunit_arm64_write(unsigned fd, const void *buffer, size_t count) {
    return call6(SYS_WRITE, fd, (uintptr_t)buffer, count, 0, 0, 0);
}

long dunit_arm64_map_rw(size_t bytes) {
    if (!bytes || bytes > SIZE_MAX - (DUNIT_PAGE_SIZE - 1u))
        return -DUNIT_EINVAL;
    return call6(SYS_MMAP, 0, bytes, DUNIT_PRIVATE_RW_PROTECTION,
                 DUNIT_PRIVATE_ANONYMOUS_FLAGS, 0, 0);
}

_Noreturn void dunit_arm64_exit(int status) {
    (void)call6(SYS_EXIT, (uintptr_t)(long)status, 0, 0, 0, 0, 0);
    for (;;) __asm__ volatile ("" ::: "memory");
}

long dunit_arm64_arena_init(struct dunit_arm64_arena *arena, size_t minimum) {
    if (!arena || !minimum || minimum > SIZE_MAX - (DUNIT_PAGE_SIZE - 1u))
        return -DUNIT_EINVAL;
    size_t rounded = (minimum + (DUNIT_PAGE_SIZE - 1u)) &
                     ~(size_t)(DUNIT_PAGE_SIZE - 1u);
    long result = dunit_arm64_map_rw(rounded);
    if (result < 0)
        return result;
    if (!result || ((uintptr_t)result & (DUNIT_PAGE_SIZE - 1u)))
        return -DUNIT_EIO;
    arena->base = (unsigned char *)(uintptr_t)result;
    arena->capacity = rounded;
    arena->used = 0;
    return 0;
}

void *dunit_arm64_arena_alloc(struct dunit_arm64_arena *arena, size_t bytes,
                             size_t alignment) {
    if (!arena || !arena->base || !bytes || !alignment ||
        alignment > DUNIT_PAGE_SIZE || (alignment & (alignment - 1)) ||
        arena->used > arena->capacity ||
        arena->used > SIZE_MAX - (alignment - 1))
        return NULL;
    size_t start = (arena->used + (alignment - 1)) & ~(alignment - 1);
    if (start > arena->capacity || bytes > arena->capacity - start)
        return NULL;
    arena->used = start + bytes;
    return arena->base + start;
}
