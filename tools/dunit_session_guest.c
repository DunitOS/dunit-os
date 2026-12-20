/* Unprivileged native-ABI fixture, staged only in a disposable System image.
 * It uses ordinary VFS/console interfaces and never names a raw disk. */
#include <stddef.h>
#include <stdint.h>
#include <dunit/errno.h>
#include <dunit/rights.h>
#include <dunit/syscall.h>

#define MARK "[SESSION-GUEST] "
#define OPEN_READ 1u
#define OPEN_WRITE 2u
#define CREATE_EXCL_WRITE (OPEN_WRITE | (1u << 2) | (1u << 5))
#define FILE 1u
#define DIRECTORY 2u
#define LAYOUT "/system/share/dunit-layout.v1"
#define CONFIG "/users/1000/config/session.conf"
#define SCHEMA "/persist/.installed-minimal-v1"
#define HOME_FILE "/users/1000/home/session-witness"
#define VAR_FILE "/var/lib/session-witness"
#define RUN_FILE "/run/session-volatile"
#define TMP_FILE "/tmp/session-volatile"

struct filestat {
    uint32_t type;
    size_t size;
};
_Static_assert(sizeof(struct filestat) == 16 && offsetof(struct filestat, size) == 8,
               "native stat layout");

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

static _Noreturn void done(int code)
{
    CALL(SYS_EXIT, code, 0, 0);
    __builtin_trap();
}

static void line(const char *text)
{
    size_t n = length(text);
    if (CALL(SYS_WRITE, 1, text, n) != (long)n)
        done(2);
}

static void require(int condition, const char *failure)
{
    if (!condition) {
        line(failure);
        done(1);
    }
}
#define CHECK(condition, label) require((condition), MARK "FAIL " label "\n")

static long info(const char *path, struct filestat *out)
{
    return CALL(SYS_STAT, path, length(path), out);
}

static void absent(const char *path)
{
    struct filestat st = {0, SIZE_MAX};
    CHECK(info(path, &st) == -DUNIT_ENOENT, "expected path to be absent");
}

static void directory(const char *path)
{
    struct filestat st = {0, SIZE_MAX};
    CHECK(info(path, &st) == 0 && st.type == DIRECTORY, "expected directory");
}

static void content(const char *path, const char *expected)
{
    size_t n = length(expected);
    struct filestat st = {0, SIZE_MAX};
    char bytes[128];
    CHECK(n <= sizeof(bytes), "fixture content too long");
    CHECK(info(path, &st) == 0 && st.type == FILE && st.size == n, "read back file and length");
    long fd = CALL(SYS_OPEN, path, length(path), OPEN_READ);
    CHECK(fd >= 0, "open for read back");
    CHECK(CALL(SYS_READ, fd, bytes, n) == (long)n, "read back exact length");
    for (size_t i = 0; i < n; ++i)
        CHECK(bytes[i] == expected[i], "read back exact bytes");
    CHECK(CALL(SYS_READ, fd, bytes, 1) == 0, "read back EOF");
    CHECK(CALL(SYS_CLOSE, fd, 0, 0) == 0, "close reader");
}

static void create(const char *path, const char *text, int durable)
{
    size_t n = length(text);
    long fd = CALL(SYS_OPEN, path, length(path), CREATE_EXCL_WRITE);
    CHECK(fd >= 0, "create exclusive witness");
    CHECK(CALL(SYS_WRITE, fd, text, n) == (long)n, "write witness");
    if (durable)
        CHECK(CALL(SYS_FSYNC, fd, 0, 0) == 0, "fsync durable witness");
    CHECK(CALL(SYS_CLOSE, fd, 0, 0) == 0, "close writer");
}

static void reject_admin(void)
{
    char scratch[64];
    /* Neither diagnostic has operands, so even regressions cannot read or
     * format any sector through these test requests. Validate the errno. */
    static const char raw[] = "blkread";
    static const char format[] = "mkfs.dunit";
    CHECK(native(SYS_TERMINAL_DIAG, (uintptr_t)raw, sizeof(raw) - 1,
                 (uintptr_t)scratch, sizeof(scratch)) == -DUNIT_EPERM, "raw diagnostic not denied");
    CHECK(native(SYS_TERMINAL_DIAG, (uintptr_t)format, sizeof(format) - 1,
                 (uintptr_t)scratch, sizeof(scratch)) == -DUNIT_EPERM, "admin diagnostic not denied");
    CHECK(CALL(SYS_HANDLE_DISPLAY_ACQUIRE, 0, 0, 0) == -DUNIT_EPERM, "display master not denied");
    CHECK(CALL(SYS_HANDLE_INPUT_ACQUIRE, 0, 0, 0) == -DUNIT_EPERM, "input master not denied");
    line(MARK "ordinary child denied raw/admin/display/input authority\n");
}

static int readonly_error(long code)
{
    return code == -DUNIT_EACCES;
}

static void readonly_system(void)
{
    CHECK(readonly_error(CALL(SYS_OPEN, LAYOUT, sizeof(LAYOUT) - 1, OPEN_WRITE)), "System writable open");
    CHECK(readonly_error(CALL(SYS_FILE_CAP_OPEN, LAYOUT, sizeof(LAYOUT) - 1, DUNIT_RIGHT_WRITE)),
          "System writable capability");
    CHECK(readonly_error(CALL(SYS_OPEN, "/session-forbidden", sizeof("/session-forbidden") - 1,
                              CREATE_EXCL_WRITE)), "mounted System root allowed a create");
    absent("/session-forbidden");
    content(LAYOUT, "DUNIT-LAYOUT-V1\n");
    line(MARK "System write open, capability, and root create denied\n");
}

static void protect_anchors(void)
{
    static const char moved[] = "/persist/session-anchor-renamed";
    CHECK(CALL(SYS_RMDIR, "/users", sizeof("/users") - 1, 0) == -DUNIT_EACCES,
          "users mount anchor removable through alias");
    CHECK(CALL(SYS_RMDIR, "/persist/var", sizeof("/persist/var") - 1, 0) == -DUNIT_EACCES,
          "var mount anchor removable through /persist");
    CHECK(native(SYS_RENAME, (uintptr_t)"/var", sizeof("/var") - 1,
                 (uintptr_t)moved, sizeof(moved) - 1) == -DUNIT_EACCES,
          "var mount anchor can be renamed across its alias");
    absent(moved);
    line(MARK "Data mount anchors refuse removal or rename\n");
}

static void persistence(void)
{
    content(CONFIG, "profile=minimal-v1\n");
    content("/persist" CONFIG, "profile=minimal-v1\n");
    content(SCHEMA, "schema=1\n");
    content(HOME_FILE, "home-through-users\n");
    content("/persist" HOME_FILE, "home-through-users\n");
    content(VAR_FILE, "var-through-persist\n");
    content("/persist" VAR_FILE, "var-through-persist\n");
    directory("/dev");
    directory("/devices");
    line(MARK "exact config and two fsynced Data witnesses; aliases coherent\n");
}

static void empty_volatile(void)
{
    directory("/run");
    directory("/tmp");
    absent(RUN_FILE);
    absent(TMP_FILE);
    absent("/persist" RUN_FILE);
    absent("/persist" TMP_FILE);
    line(MARK "both volatile witnesses absent\n");
}

static void seed_volatile(void)
{
    create(RUN_FILE, "run-witness\n", 0);
    absent(TMP_FILE);
    create(TMP_FILE, "tmp-witness\n", 0);
    content(RUN_FILE, "run-witness\n");
    content(TMP_FILE, "tmp-witness\n");
    absent("/persist" RUN_FILE);
    absent("/persist" TMP_FILE);
    line(MARK "distinct /run and /tmp witnesses present before host reset\n");
}

__attribute__((force_align_arg_pointer)) _Noreturn void _start(size_t argc, const char *const *argv)
{
    CHECK(argc == 2 && argv, "usage seed|verify-reset|verify");
    readonly_system();
    reject_admin();
    protect_anchors();
    empty_volatile();
    if (same(argv[1], "seed")) {
        create(HOME_FILE, "home-through-users\n", 1);
        create("/persist" VAR_FILE, "var-through-persist\n", 1);
        persistence();
        seed_volatile();
        line(MARK "seed complete\n");
    } else if (same(argv[1], "verify-reset")) {
        persistence();
        seed_volatile();
        line(MARK "first read-back complete\n");
    } else if (same(argv[1], "verify")) {
        persistence();
        line(MARK "second read-back complete\n");
    } else {
        CHECK(0, "unknown mode");
    }
    done(0);
}
