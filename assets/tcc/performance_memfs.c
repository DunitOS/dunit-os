/* Fixed metadata and one-byte I/O workload for OP8. Trial zero is warmup. */
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

#define ROOT "/tmp/op8-memfs"
#define FILES 1024u
#define OPERATIONS 8192u

static void fail(const char *operation) {
    fprintf(stderr, "[MEMFS-PERF] FAIL %s errno=%d\n", operation, errno);
    exit(1);
}

static uint64_t now_ns(void) {
    struct timespec time;
    if (clock_gettime(CLOCK_MONOTONIC, &time))
        fail("clock_gettime");
    return (uint64_t)time.tv_sec * 1000000000ull + time.tv_nsec;
}

static void make_path(char *path, size_t capacity, unsigned index) {
    int written = snprintf(path, capacity, ROOT "/file-%04u", index);
    if (written < 0 || (size_t)written >= capacity)
        fail("path");
}

static void create_file(const char *path, unsigned char value) {
    int fd = open(path, O_WRONLY | O_CREAT | O_EXCL, 0600);
    if (fd < 0 || write(fd, &value, 1) != 1 || close(fd))
        fail("create/write/close");
}

static unsigned char read_byte(int fd) {
    unsigned char value;
    if (read(fd, &value, 1) != 1)
        fail("read byte");
    return value;
}

static void verify_rename_unlink(void) {
    const char *before = ROOT "/before";
    const char *after = ROOT "/after";
    const char *child_before = ROOT "/before/child";
    const char *child_after = ROOT "/after/child";
    if (mkdir(before, 0700))
        fail("mkdir subtree");
    create_file(child_before, 17);
    int original = open(child_before, O_RDONLY);
    int second = open(child_before, O_RDONLY);
    if (original < 0 || second < 0 || rename(before, after))
        fail("open and rename subtree");
    struct stat st;
    if (stat(child_before, &st) != -1 || errno != ENOENT ||
        stat(child_after, &st) || st.st_size != 1)
        fail("renamed paths");
    if (unlink(child_after))
        fail("unlink original");
    create_file(child_after, 29);
    int replacement = open(child_after, O_RDONLY);
    if (replacement < 0 || read_byte(original) != 17 || close(original) ||
        fstat(second, &st) || st.st_size != 1 || read_byte(second) != 17 ||
        close(second) || read_byte(replacement) != 29 || close(replacement) ||
        unlink(child_after) || rmdir(after))
        fail("descriptor identity");
    puts("[MEMFS-PERF] rename, unlink and replacement preserve descriptor identity");
}

static void measure(unsigned trial, int read_payload) {
    unsigned long long checksum = 0;
    uint64_t start = now_ns();
    for (unsigned i = 0; i < OPERATIONS; ++i) {
        unsigned index = (i * 73u + trial * 17u) % FILES;
        char path[64];
        make_path(path, sizeof path, index);
        if (read_payload) {
            int fd = open(path, O_RDONLY);
            if (fd < 0)
                fail("open existing");
            unsigned char value = read_byte(fd);
            if (value != (unsigned char)index || close(fd))
                fail("payload or close");
            checksum += value;
        } else {
            struct stat st;
            if (stat(path, &st) || !S_ISREG(st.st_mode) || st.st_size != 1)
                fail("stat existing");
            checksum += st.st_size;
        }
    }
    uint64_t elapsed = now_ns() - start;
    unsigned long long expected = read_payload ? OPERATIONS * 255ull / 2 : OPERATIONS;
    if (checksum != expected)
        fail("checksum");
    printf("[MEMFS-PERF] {\"scene\":\"%s\",\"trial\":%u,\"operations\":%u,"
           "\"checksum\":%llu,\"elapsed_ns\":%llu}\n",
           read_payload ? "open-read-close" : "stat", trial, OPERATIONS, checksum,
           (unsigned long long)elapsed);
}

int main(void) {
    if (mkdir(ROOT, 0700))
        fail("mkdir workload");
    verify_rename_unlink();
    for (unsigned i = 0; i < FILES; ++i) {
        char path[64];
        make_path(path, sizeof path, i);
        create_file(path, (unsigned char)i);
    }
    for (unsigned trial = 0; trial < 6; ++trial) {
        measure(trial, 0);
        measure(trial, 1);
    }
    for (unsigned i = 0; i < FILES; ++i) {
        char path[64];
        make_path(path, sizeof path, i);
        if (unlink(path))
            fail("unlink workload");
    }
    if (rmdir(ROOT))
        fail("rmdir workload");
    puts("[MEMFS-PERF] all checks passed");
    return 0;
}
