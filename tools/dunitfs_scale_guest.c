/* Native ABI fixture for the opt-in DunitFS v3 Data scale acceptance scene.
 * Built and embedded only by test_dunitfs_scale.py, never shipped in Minimal. */
#include <stddef.h>
#include <stdint.h>

#include <dunit/errno.h>
#include <dunit/rights.h>
#include <dunit/syscall.h>
#include <dunit/transfer.h>

#define MARK "[DUNITFS-SCALE] "
#define DIRECTORY "/persist/scale"
#define FILES 1000u
#define NODE_CAPACITY 1024u
#define FILL (NODE_CAPACITY - 2u - FILES) /* one explicit directory and the config file */
#define CONFIG_ID (FILES + FILL)
#define FULL_CHILDREN (CONFIG_ID + 1u)
#define PATH_CAPACITY sizeof(DIRECTORY "/config.toml")
#define RENAMED 512u
#define REPLACED 513u
#define LARGE_FILE 999u
#define LARGE_SIZE (65536u + 513u)
#define OPEN_READ (1u << 0)
#define OPEN_CREATE_EXCL_WRITE ((1u << 1) | (1u << 2) | (1u << 5))
#define FILE_TYPE_FILE 1u

/* Native UserDirEntry and UserFileStat wire layouts, not POSIX structures. */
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
               "native readdir entry layout");
_Static_assert(sizeof(struct filestat) == 16 && offsetof(struct filestat, size) == 8,
               "native stat layout");

/* The ~80 KiB ABI directory buffer belongs in mapped data, not on the stack. */
static struct direntry entries[NODE_CAPACITY];
static uint8_t seen[NODE_CAPACITY];
static uint8_t io_buffer[4096];
static const char *phase;
static const char config[] = "format = 3\nfiles = 1000\nprofile = \"minimal\"\n";

static long native(long number, uintptr_t a, uintptr_t b, uintptr_t c,
                   uintptr_t d, uintptr_t e, uintptr_t f)
{
    register uintptr_t r10 __asm__("r10") = d;
    register uintptr_t r8 __asm__("r8") = e;
    register uintptr_t r9 __asm__("r9") = f;
    __asm__ volatile("syscall" : "+a"(number)
                     : "D"(a), "S"(b), "d"(c), "r"(r10), "r"(r8), "r"(r9)
                     : "rcx", "r11", "memory");
    return number;
}
#define CALL(n, a, b, c) native((n), (uintptr_t)(a), (uintptr_t)(b), (uintptr_t)(c), 0, 0, 0)

static size_t length(const char *text)
{
    size_t size = 0;
    while (text[size])
        ++size;
    return size;
}

static int same(const char *a, const char *b)
{
    while (*a && *a == *b) {
        ++a;
        ++b;
    }
    return *a == *b;
}

static _Noreturn void stop(int code)
{
    CALL(SYS_EXIT, code, 0, 0);
    __builtin_trap();
}

static void output(const char *text)
{
    size_t remaining = length(text);
    while (remaining) {
        long n = CALL(SYS_WRITE, 1, text, remaining);
        if (n <= 0 || (size_t)n > remaining)
            stop(2);
        text += n;
        remaining -= n;
    }
}

struct record {
    char text[256];
    size_t len;
};

static void append(struct record *record, const char *text)
{
    while (*text) {
        if (record->len == sizeof(record->text))
            stop(2);
        record->text[record->len++] = *text++;
    }
}

static void number(struct record *record, long value)
{
    char buf[21];
    unsigned long magnitude = (unsigned long)value;
    if (value < 0) {
        append(record, "-");
        magnitude = 0 - magnitude;
    }
    size_t offset = sizeof(buf) - 1;
    buf[offset] = '\0';
    do {
        buf[--offset] = (char)('0' + magnitude % 10);
        magnitude /= 10;
    } while (magnitude);
    append(record, buf + offset);
}

static void emit(struct record *record)
{
    /* The native serial route tags each write, so send complete records. */
    append(record, "\n");
    if (CALL(SYS_WRITE, 1, record->text, record->len) != (long)record->len)
        stop(2);
}

static _Noreturn void fail(const char *what, const char *name, long got, long expected)
{
    struct record record;
    record.len = 0;
    append(&record, MARK "FAIL phase=");
    append(&record, phase);
    append(&record, " operation=");
    append(&record, what);
    append(&record, " subject=");
    append(&record, name);
    append(&record, " actual=");
    number(&record, got);
    append(&record, " expected=");
    number(&record, expected);
    emit(&record);
    stop(1);
}

static void expect(const char *what, const char *name, long got, long expected)
{
    if (got != expected)
        fail(what, name, got, expected);
}

static long opened(const char *what, const char *name, long got)
{
    if (got < 0)
        fail(what, name, got, 0);
    return got;
}

static uint64_t now_ms(void)
{
    uint64_t time[2];
    expect("clock_gettime", "monotonic", CALL(SYS_CLOCK_GET_TIME, 1, time, 0), 0);
    return time[0] * 1000 + time[1] / 1000000;
}

static void timing(const char *stage, uint64_t start)
{
    uint64_t elapsed = now_ms() - start;
    struct record record;
    record.len = 0;
    append(&record, MARK "timing phase=");
    append(&record, stage);
    append(&record, " ms=");
    number(&record, (long)elapsed);
    emit(&record);
}

static void path_for(char path[PATH_CAPACITY], char kind, unsigned id)
{
    if (kind == 'c') {
        const char path_config[] = DIRECTORY "/config.toml";
        for (size_t i = 0; i < sizeof(path_config); ++i)
            path[i] = path_config[i];
        return;
    }
    const char prefix[] = DIRECTORY "/";
    for (size_t i = 0; i < sizeof(prefix) - 1; ++i)
        path[i] = prefix[i];
    path[sizeof(prefix) - 1] = kind;
    for (unsigned i = 0; i < 4; ++i) {
        path[sizeof(prefix) + 3 - i] = (char)('0' + id % 10);
        id /= 10;
    }
    path[sizeof(prefix) + 4] = '\0';
}

static size_t file_size(char kind, unsigned id)
{
    static const unsigned sizes[] = {0, 1, 511, 512, 513, 17, 1024, 33};
    if (kind == 'c')
        return sizeof(config) - 1;
    if (kind == 'x')
        return 0;
    if (kind == 'r')
        return 513;
    if (id == LARGE_FILE)
        return LARGE_SIZE;
    return sizes[id % (sizeof(sizes) / sizeof(sizes[0]))];
}

static uint8_t file_byte(char kind, unsigned id, size_t offset)
{
    if (kind == 'c')
        return (uint8_t)config[offset];
    return (uint8_t)(id * 73u + (id >> 8) * 29u + offset * 31u + (offset >> 8) * 17u
                     + (kind == 'r' ? 193u : 0u));
}

static void put(char kind, unsigned id)
{
    char path[PATH_CAPACITY];
    path_for(path, kind, id);
    long fd = opened("create", path, CALL(SYS_OPEN, path, length(path), OPEN_CREATE_EXCL_WRITE));
    size_t bytes = file_size(kind, id);
    for (size_t offset = 0; offset < bytes;) {
        size_t chunk = bytes - offset;
        if (chunk > sizeof(io_buffer))
            chunk = sizeof(io_buffer);
        for (size_t i = 0; i < chunk; ++i)
            io_buffer[i] = file_byte(kind, id, offset + i);
        expect("write", path, CALL(SYS_WRITE, fd, io_buffer, chunk), (long)chunk);
        offset += chunk;
    }
    expect("fsync", path, CALL(SYS_FSYNC, fd, 0, 0), 0);
    expect("close writer", path, CALL(SYS_CLOSE, fd, 0, 0), 0);
}

static void get(char kind, unsigned id)
{
    char path[PATH_CAPACITY];
    path_for(path, kind, id);
    size_t bytes = file_size(kind, id);
    struct filestat st = {0, SIZE_MAX};
    expect("stat", path, CALL(SYS_STAT, path, length(path), &st), 0);
    expect("stat type", path, st.type, FILE_TYPE_FILE);
    expect("stat size", path, (long)st.size, (long)bytes);
    long fd = opened("open reader", path, CALL(SYS_OPEN, path, length(path), OPEN_READ));
    for (size_t offset = 0; offset < bytes;) {
        size_t chunk = bytes - offset;
        if (chunk > sizeof(io_buffer))
            chunk = sizeof(io_buffer);
        long n = CALL(SYS_READ, fd, io_buffer, chunk);
        if (n <= 0 || (size_t)n > chunk)
            fail("read", path, n, (long)chunk);
        for (long i = 0; i < n; ++i)
            expect("payload byte", path, io_buffer[i], file_byte(kind, id, offset + (size_t)i));
        offset += (size_t)n;
    }
    expect("EOF", path, CALL(SYS_READ, fd, io_buffer, 1), 0);
    expect("close reader", path, CALL(SYS_CLOSE, fd, 0, 0), 0);
}

enum scene { INITIAL, ONE_FREE, FULL };

static int present(enum scene scene, unsigned id)
{
    return scene == INITIAL ? id < FILES :
           id < FULL_CHILDREN && !(scene == ONE_FREE && id == REPLACED);
}

static char present_name(enum scene scene, unsigned id)
{
    if (id == CONFIG_ID)
        return 'c';
    if (id >= FILES)
        return 'x';
    if (scene != INITIAL && id == RENAMED)
        return 'm';
    if (scene == FULL && id == REPLACED)
        return 'r';
    return 'f';
}

static void exact_entries(const char *api, long count, enum scene scene)
{
    long expected = scene == INITIAL ? FILES : FULL_CHILDREN - (scene == ONE_FREE);
    expect(api, "entry count", count, expected);
    for (unsigned i = 0; i < NODE_CAPACITY; ++i)
        seen[i] = 0;
    for (long i = 0; i < count; ++i) {
        const struct direntry *entry = &entries[i];
        expect(api, "entry type", entry->type, FILE_TYPE_FILE);
        if (entry->name[0] == 'c') {
            static const char name[] = "config.toml";
            if (!present(scene, CONFIG_ID))
                fail(api, "unexpected config", 1, 0);
            expect(api, "config name length", (long)entry->name_len, sizeof(name) - 1);
            for (size_t j = 0; j < sizeof(name) - 1; ++j)
                expect(api, "config name byte", entry->name[j], name[j]);
            expect(api, "duplicate config", seen[CONFIG_ID], 0);
            seen[CONFIG_ID] = 1;
            continue;
        }
        expect(api, "name length", (long)entry->name_len, 5);
        unsigned id = 0;
        for (unsigned j = 1; j < 5; ++j) {
            if (entry->name[j] < '0' || entry->name[j] > '9')
                fail(api, "invalid decimal digit", entry->name[j], '0');
            id = 10 * id + (unsigned)(entry->name[j] - '0');
        }
        if (entry->name[0] == 'x')
            id += FILES;
        if (!present(scene, id))
            fail(api, "unexpected entry ID", id, -1);
        expect(api, "wrong name prefix", entry->name[0], present_name(scene, id));
        expect(api, "duplicate entry ID", seen[id], 0);
        seen[id] = 1;
    }
    for (unsigned id = 0; id < FULL_CHILDREN; ++id) {
        if (present(scene, id) && !seen[id])
            fail(api, "missing entry ID", id, -1);
    }
}

static long dir_cap(unsigned rights)
{
    return opened("capability open", DIRECTORY, CALL(SYS_FILE_CAP_OPEN, DIRECTORY,
                  sizeof(DIRECTORY) - 1, rights));
}

static void listings(enum scene scene)
{
    long cap = dir_cap(DUNIT_RIGHT_READ);
    long total = scene == INITIAL ? FILES : FULL_CHILDREN - (scene == ONE_FREE);
    expect("capability readdir", "size query",
           native(SYS_FILE_CAP_OP, (uintptr_t)cap, DUNIT_FILE_OP_READ_DIR, 0, 0, 0, 0), total);
    for (unsigned i = 0; i < NODE_CAPACITY; ++i)
        entries[i].name_len = 0;
    long count = native(SYS_FILE_CAP_OP, (uintptr_t)cap, DUNIT_FILE_OP_READ_DIR,
                        (uintptr_t)entries, NODE_CAPACITY, 0, 0);
    exact_entries("capability readdir", count, scene);
    expect("close directory capability", DIRECTORY, CALL(SYS_HANDLE_CLOSE, cap, 0, 0), 0);
    for (unsigned i = 0; i < NODE_CAPACITY; ++i)
        entries[i].name_len = 0;
    count = native(SYS_READDIR, (uintptr_t)DIRECTORY, sizeof(DIRECTORY) - 1,
                   (uintptr_t)entries, NODE_CAPACITY, 0, 0);
    exact_entries("ordinary readdir", count, scene);
}

static void all_contents(enum scene scene)
{
    for (unsigned id = 0; id < FULL_CHILDREN; ++id) {
        if (present(scene, id)) {
            char kind = present_name(scene, id);
            get(kind, kind == 'x' ? id - FILES : id);
        }
    }
}

static void absent(char kind, unsigned id)
{
    char path[PATH_CAPACITY];
    struct filestat st = {0, SIZE_MAX};
    path_for(path, kind, id);
    expect("old name absent", path, CALL(SYS_STAT, path, length(path), &st), -DUNIT_ENOENT);
}

static void full_errors(void)
{
    const char excess[] = DIRECTORY "/x9999";
    expect("node exhaustion via open", excess,
           CALL(SYS_OPEN, excess, sizeof(excess) - 1, OPEN_CREATE_EXCL_WRITE), -DUNIT_ENOSPC);
    expect("node exhaustion via mkdir", excess,
           CALL(SYS_MKDIR, excess, sizeof(excess) - 1, 0), -DUNIT_ENOSPC);
    long cap = dir_cap(DUNIT_RIGHT_WRITE);
    expect("node exhaustion via capability", "x9999",
           native(SYS_FILE_CAP_OP, (uintptr_t)cap, DUNIT_FILE_OP_CREATE_CHILD,
                  (uintptr_t)"x9999", 5, FILE_TYPE_FILE, DUNIT_RIGHT_WRITE), -DUNIT_ENOSPC);
    expect("close write capability", DIRECTORY, CALL(SYS_HANDLE_CLOSE, cap, 0, 0), 0);
    absent('x', 9999);
}

static void verify_full(void)
{
    listings(FULL);
    all_contents(FULL);
    absent('f', RENAMED);
    absent('f', REPLACED);
    absent('x', 9999);
}

static void seed(void)
{
    char src[PATH_CAPACITY], dst[PATH_CAPACITY];
    uint64_t start = now_ms();
    expect("mkdir", DIRECTORY, CALL(SYS_MKDIR, DIRECTORY, sizeof(DIRECTORY) - 1, 0), 0);
    for (unsigned id = 0; id < FILES; ++id) {
        put('f', id);
        if ((id + 1) % 250 == 0) {
            struct record record;
            record.len = 0;
            append(&record, MARK "progress fsynced=");
            number(&record, id + 1);
            emit(&record);
        }
    }
    timing("create_write_fsync_1000", start);
    start = now_ms();
    listings(INITIAL);
    all_contents(INITIAL);
    timing("initial_all_entries_and_payloads", start);
    output(MARK "initial children=1000 ordinary+capability all-content\n");

    start = now_ms();
    put('c', CONFIG_ID);
    for (unsigned id = 0; id < FILL; ++id)
        put('x', id);
    full_errors();
    output(MARK "capacity nodes=1024 path+mkdir+capability ENOSPC\n");

    path_for(src, 'f', RENAMED);
    path_for(dst, 'm', RENAMED);
    expect("rename while full", src, native(SYS_RENAME, (uintptr_t)src, length(src),
           (uintptr_t)dst, length(dst), 0, 0), 0);
    path_for(src, 'f', REPLACED);
    expect("unlink while full", src, CALL(SYS_UNLINK, src, length(src), 0), 0);
    listings(ONE_FREE);
    put('r', REPLACED);
    full_errors();
    timing("fill_rename_unlink_reuse", start);
    start = now_ms();
    verify_full();
    timing("full_all_entries_and_payloads", start);
    output(MARK "seeded children=1023 rename+unlink+reuse ordinary+capability all-content\n");
}

/* The kernel supplies argc/argv in rdi/rsi and starts with a 16-byte aligned
 * stack. force_align_arg_pointer lets the C entry satisfy SysV call alignment. */
__attribute__((force_align_arg_pointer)) _Noreturn void _start(size_t argc, const char *const *argv)
{
    phase = "arguments";
    if (argc != 2 || !argv)
        fail("usage", "seed|verify", (long)argc, 2);
    if (same(argv[1], "seed")) {
        phase = "seed";
        seed();
    } else if (same(argv[1], "verify")) {
        phase = "verify";
        uint64_t start = now_ms();
        verify_full();
        timing("read_only_all_entries_and_payloads", start);
        output(MARK "read-back children=1023 rename+unlink+reuse ordinary+capability all-content\n");
        output(MARK "config.toml payload verified\n");
    } else {
        fail("usage", "seed|verify", 0, 1);
    }
    stop(0);
}
