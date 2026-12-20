/* Unprivileged native-ABI fixture for deterministic DunitFS publication EIO.
 * Built into a disposable System partition only by test_dunitfs_recovery.py. */
#include <stddef.h>
#include <stdint.h>
#include <dunit/errno.h>
#include <dunit/syscall.h>

#define MARK "[DUNITFS-RECOVERY] "
#define TXN "/persist/txn"
#define OLD TXN "/old"
#define NEW TXN "/new"
#define BLOCKED TXN "/blocked"
#define OPEN_READ 1u
#define CREATE_EXCL_WRITE ((1u << 1) | (1u << 2) | (1u << 5))
#define FILE 1u
#define DIRECTORY 2u

struct direntry {
    char name[64];
    size_t name_len;
    uint32_t type;
};
struct filestat {
    uint32_t type;
    size_t size;
};
_Static_assert(sizeof(struct direntry) == 80 && offsetof(struct direntry, type) == 72,
               "native readdir entry size");
_Static_assert(sizeof(struct filestat) == 16 && offsetof(struct filestat, size) == 8,
               "native stat size");

static long native(long number, uintptr_t a, uintptr_t b, uintptr_t c, uintptr_t d)
{
    register uintptr_t r10 __asm__("r10") = d;
    register uintptr_t r8 __asm__("r8") = 0;
    register uintptr_t r9 __asm__("r9") = 0;
    __asm__ volatile("syscall" : "+a"(number)
                     : "D"(a), "S"(b), "d"(c), "r"(r10), "r"(r8), "r"(r9)
                     : "rcx", "r11", "memory");
    return number;
}
#define CALL(n, a, b, c) native((n), (uintptr_t)(a), (uintptr_t)(b), (uintptr_t)(c), 0)

static size_t length(const char *text)
{
    size_t n = 0;
    while (text[n])
        ++n;
    return n;
}

static int same(const char *a, const char *b)
{
    while (*a && *a == *b) {
        ++a;
        ++b;
    }
    return *a == *b;
}

static _Noreturn void exit_with(int code)
{
    CALL(SYS_EXIT, code, 0, 0);
    __builtin_trap();
}

static void line(const char *text)
{
    size_t n = length(text);
    if (CALL(SYS_WRITE, 1, text, n) != (long)n)
        exit_with(2);
}

static void require(int condition, const char *failure)
{
    if (!condition) {
        line(failure);
        exit_with(1);
    }
}
#define CHECK(condition, label) require((condition), MARK "FAIL " label "\n")

static long stat_path(const char *path, struct filestat *out)
{
    return CALL(SYS_STAT, path, length(path), out);
}

static void mkdir_path(const char *path)
{
    CHECK(CALL(SYS_MKDIR, path, length(path), 0) == 0, "seed mkdir");
}

static void create_file(const char *path, const uint8_t *payload, size_t n)
{
    long fd = CALL(SYS_OPEN, path, length(path), CREATE_EXCL_WRITE);
    CHECK(fd >= 0, "seed create");
    CHECK(CALL(SYS_WRITE, fd, payload, n) == (long)n, "seed write");
    CHECK(CALL(SYS_FSYNC, fd, 0, 0) == 0, "seed fsync");
    CHECK(CALL(SYS_CLOSE, fd, 0, 0) == 0, "seed close");
}

static void check_file(const char *path, const uint8_t *payload, size_t n)
{
    struct filestat info = {0, SIZE_MAX};
    uint8_t bytes[64];
    CHECK(n <= sizeof(bytes), "fixture payload too large");
    CHECK(stat_path(path, &info) == 0 && info.type == FILE && info.size == n, "read-back stat");
    long fd = CALL(SYS_OPEN, path, length(path), OPEN_READ);
    CHECK(fd >= 0, "read-back open");
    CHECK(CALL(SYS_READ, fd, bytes, n) == (long)n, "read-back length");
    for (size_t i = 0; i < n; ++i)
        CHECK(bytes[i] == payload[i], "read-back bytes");
    CHECK(CALL(SYS_READ, fd, bytes, 1) == 0, "read-back EOF");
    CHECK(CALL(SYS_CLOSE, fd, 0, 0) == 0, "read-back close");
}

static long list(const char *path, struct direntry entries[4])
{
    return native(SYS_READDIR, (uintptr_t)path, length(path), (uintptr_t)entries, 4);
}

static int entry_is(const struct direntry *entry, const char *name, uint32_t type)
{
    size_t n = length(name);
    if (entry->type != type || entry->name_len != n || n > sizeof(entry->name))
        return 0;
    for (size_t i = 0; i < n; ++i)
        if (entry->name[i] != name[i])
            return 0;
    return 1;
}

static const uint8_t left[] = {0x4c, 0x00, 0xff, 0x23, 0x18, 0x6a};
static const uint8_t right[] = {0x52, 0x5d, 0x02, 0x61, 0x9f, 0x21, 0x00};

static void verify(int use_new)
{
    struct direntry entries[4];
    struct filestat unused = {0, SIZE_MAX};
    const char *present = use_new ? NEW : OLD;
    const char *absent = use_new ? OLD : NEW;
    CHECK(list("/persist", entries) == 1 && entry_is(&entries[0], "txn", DIRECTORY),
          "exact Data root manifest");
    CHECK(list(TXN, entries) == 1, "exact parent count");
    CHECK(entry_is(&entries[0], use_new ? "new" : "old", DIRECTORY), "exact parent name/type");
    CHECK(stat_path(absent, &unused) == -DUNIT_ENOENT, "other tree absent");
    CHECK(stat_path(BLOCKED, &unused) == -DUNIT_ENOENT, "failed follow-up absent");
    CHECK(list(present, entries) == 2, "exact child count");
    CHECK((entry_is(&entries[0], "left", FILE) && entry_is(&entries[1], "right", FILE)) ||
          (entry_is(&entries[1], "left", FILE) && entry_is(&entries[0], "right", FILE)),
          "exact child names/types");
    check_file(use_new ? NEW "/left" : OLD "/left", left, sizeof(left));
    check_file(use_new ? NEW "/right" : OLD "/right", right, sizeof(right));
    line(use_new ? MARK "new tree exact; both payloads unchanged\n" :
                   MARK "old tree exact; both payloads unchanged\n");
}

static long rename_tree(void)
{
    return native(SYS_RENAME, (uintptr_t)OLD, sizeof(OLD) - 1, (uintptr_t)NEW, sizeof(NEW) - 1);
}

__attribute__((force_align_arg_pointer)) _Noreturn void _start(size_t argc, const char *const *argv)
{
    CHECK(argc == 2 && argv, "usage seed|apply|fault|old|new|repair");
    if (same(argv[1], "seed")) {
        mkdir_path(TXN);
        mkdir_path(OLD);
        create_file(OLD "/left", left, sizeof(left));
        create_file(OLD "/right", right, sizeof(right));
        verify(0);
        line(MARK "two sentinel files fsynced\n");
    } else if (same(argv[1], "apply")) {
        CHECK(rename_tree() == 0, "control rename");
        verify(1);
        line(MARK "control rename succeeded\n");
    } else if (same(argv[1], "fault")) {
        CHECK(rename_tree() == -DUNIT_EIO, "rename must return EIO");
        CHECK(CALL(SYS_MKDIR, BLOCKED, sizeof(BLOCKED) - 1, 0) == -DUNIT_EIO,
              "second mutation must return EIO after fault");
        line(MARK "rename EIO; second mutation blocked with EIO\n");
    } else if (same(argv[1], "old")) {
        verify(0);
    } else if (same(argv[1], "new")) {
        verify(1);
    } else if (same(argv[1], "repair")) {
        long fd = CALL(SYS_OPEN, NEW "/left", sizeof(NEW "/left") - 1, OPEN_READ);
        CHECK(fd >= 0, "repair open");
        CHECK(CALL(SYS_FSYNC, fd, 0, 0) == 0, "repair fsync");
        CHECK(CALL(SYS_CLOSE, fd, 0, 0) == 0, "repair close");
        verify(1);
        line(MARK "explicit fsync repaired publication\n");
    } else {
        CHECK(0, "unknown mode");
    }
    exit_with(0);
}
