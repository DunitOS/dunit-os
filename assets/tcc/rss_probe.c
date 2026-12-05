/* OP8 process RSS snapshots from the existing smoke pipeline profile. */
#include <dunit/syscall.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>

enum {
    PAGE_BYTES = 4096,
    ANON_BYTES = 16 * 1024 * 1024,
    TOUCHED_PAGES = 32,
    ALIAS_BYTES = 16 * PAGE_BYTES,
};

static long native_call(long number, long a, long b, long c) {
    long result;
    __asm__ volatile("syscall" : "=a"(result)
                     : "a"(number), "D"(a), "S"(b), "d"(c) : "rcx", "r11", "memory");
    return result;
}

static void require(int condition, const char *operation) {
    if (!condition) {
        fprintf(stderr, "[RSS-PROBE] FAIL %s\n", operation);
        exit(1);
    }
}

static void touch_sparse(volatile uint8_t *data) {
    for (size_t i = 0; i < TOUCHED_PAGES; ++i)
        data[i * (ANON_BYTES / TOUCHED_PAGES)] = (uint8_t)(i ^ 0xa5);
    for (size_t i = 0; i < TOUCHED_PAGES; ++i)
        require(data[i * (ANON_BYTES / TOUCHED_PAGES)] == (uint8_t)(i ^ 0xa5), "sparse data");
}

struct Aliases {
    long handle;
    volatile uint8_t *first;
    volatile uint8_t *second;
};

static struct Aliases map_aliases(void) {
    long handle = native_call(SYS_HANDLE_CREATE_SHARED, ALIAS_BYTES, 0, 0);
    require(handle > 0, "allocate shared object");
    long first = native_call(SYS_HANDLE_MAP, handle, 0, ALIAS_BYTES);
    long second = native_call(SYS_HANDLE_MAP, handle, 0, ALIAS_BYTES);
    require(first > 0 && second > 0 && first != second, "map distinct aliases");
    struct Aliases aliases = {handle, (volatile uint8_t *)first, (volatile uint8_t *)second};
    for (size_t i = 0; i < ALIAS_BYTES / PAGE_BYTES; ++i)
        aliases.first[i * PAGE_BYTES] = (uint8_t)(i ^ 0x5a);
    for (size_t i = 0; i < ALIAS_BYTES / PAGE_BYTES; ++i)
        require(aliases.second[i * PAGE_BYTES] == (uint8_t)(i ^ 0x5a), "shared data");
    return aliases;
}

static void release_aliases(struct Aliases *aliases) {
    require(!munmap((void *)aliases->first, ALIAS_BYTES), "unmap first alias");
    require(!munmap((void *)aliases->second, ALIAS_BYTES), "unmap second alias");
    require(!native_call(SYS_HANDLE_CLOSE, aliases->handle, 0, 0), "close shared handle");
    aliases->handle = 0;
}

int main(int argc, char **argv) {
    require(argc == 2, "stage argument");
    const char *stage = argv[1];
    int reserved = !strcmp(stage, "reserved");
    int sparse = !strcmp(stage, "sparse");
    int protected = !strcmp(stage, "protected");
    int alias = !strcmp(stage, "alias");
    int released = !strcmp(stage, "released");
    require(reserved || sparse || protected || alias || released || !strcmp(stage, "baseline"),
            "known stage");

    void *anon = NULL;
    if (reserved || sparse || protected || released) {
        anon = mmap(NULL, ANON_BYTES, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
        require(anon != MAP_FAILED, "reserve lazy anonymous space");
        if (!reserved)
            touch_sparse(anon);
        if (protected)
            require(!mprotect(anon, ANON_BYTES, PROT_NONE), "protect touched pages");
    }

    struct Aliases aliases = {0};
    if (alias || released)
        aliases = map_aliases();
    if (released) {
        release_aliases(&aliases);
        require(!munmap(anon, ANON_BYTES), "release sparse mapping");
        anon = NULL;
    }

    require(!native_call(SYS_DEBUG_LOG, 9, 0, 0), "begin pipeline profile");
    require(!native_call(SYS_DEBUG_LOG, 8, 0, 0), "report user RSS");

    if (aliases.handle)
        release_aliases(&aliases);
    if (anon)
        require(!munmap(anon, ANON_BYTES), "release anonymous space");
    char record[80];
    int length = snprintf(record, sizeof record, "[RSS-PROBE] stage=%s passed\n", stage);
    require(length > 0 && (size_t)length < sizeof record && write(1, record, length) == length,
            "write result");
    return 0;
}
