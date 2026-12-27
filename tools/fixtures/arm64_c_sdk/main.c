#include <dunit/arm64_freestanding.h>

static volatile unsigned initialized = 0x12345678;
static volatile unsigned zeroed[64];

static int same_string(const char *a, const char *b) {
    while (*a && *a == *b) { ++a; ++b; }
    return *a == *b;
}

static int emit(const char *text, size_t size) {
    while (size) {
        long wrote = dunit_arm64_write(1, text, size);
        if (wrote <= 0 || (size_t)wrote > size) return 0;
        text += wrote;
        size -= (size_t)wrote;
    }
    return 1;
}

int dunit_arm64_main(const struct dunit_arm64_boot *boot) {
    if (boot->argc != 1 || !same_string(boot->argv[0], "/app/arm64_c_sdk") ||
        boot->argv[1] || boot->envp[0] || (boot->initial_sp & 15u))
        return 10;
    if (initialized != 0x12345678) return 11;
    for (unsigned i = 0; i < 64; ++i) if (zeroed[i] != 0) return 12;
    zeroed[31] = 123;
    if (zeroed[31] != 123) return 13;

    struct dunit_arm64_arena arena;
    if (dunit_arm64_arena_init(&arena, 8192) || arena.capacity != 8192 ||
        arena.used != 0) return 14;
    unsigned char *tiny = dunit_arm64_arena_alloc(&arena, 13, 16);
    unsigned char *data = dunit_arm64_arena_alloc(&arena, 6000, 64);
    if (!tiny || !data || ((uintptr_t)tiny & 15u) || ((uintptr_t)data & 63u) ||
        tiny + 13 > data || arena.used != 6064) return 15;
    for (unsigned i = 0; i < 13; ++i) if (tiny[i] != 0) return 16;
    for (unsigned i = 0; i < 13; ++i) tiny[i] = (unsigned char)(i + 91);
    size_t before = arena.used;
    if (dunit_arm64_arena_alloc(&arena, 4096, 16) || arena.used != before)
        return 17;

    size_t off = 0;
    while (off < 3072) {
        long n = dunit_arm64_read(0, data + off, 3072 - off);
        if (n <= 0 || (size_t)n > 3072 - off) return 18;
        off += (size_t)n;
    }
    uint64_t hash = UINT64_C(14695981039346656037);
    for (size_t i = 0; i < off; ++i) {
        hash ^= data[i];
        hash *= UINT64_C(1099511628211);
    }
    for (unsigned i = 0; i < 13; ++i) if (tiny[i] != i + 91) return 19;
    static const char header[] =
        "AArch64 C: argc=1 argv=/app/arm64_c_sdk env=0 spmod16=0 data+bss=ok\n"
        "arena: mapped=8192 aligned=16,64 used=6064 input=3072 fnv1a64=";
    char digest[17];
    static const char hex[] = "0123456789abcdef";
    for (unsigned i = 0; i < 16; ++i) digest[i] = hex[(hash >> (60 - 4*i)) & 15];
    digest[16] = '\n';
    if (!emit(header, sizeof(header) - 1) || !emit(digest, sizeof(digest))) return 20;
    return 0;
}
