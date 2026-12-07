/* Fixed-work DunitFS sequential I/O and explicit fsync timing. */
#include <dunit/syscall.h>
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

enum {
    FILE_BYTES = 2 * 1024 * 1024, TRIALS = 6,
    STREAM_BYTES = 256 * 1024, SMALL_READ = 512, STREAM_START = 17,
};
static unsigned char expected[FILE_BYTES];
static unsigned char received[FILE_BYTES];
static const char *const paths[] = {"/persist/op8-4k.dat", "/persist/op8-64k.dat"};

static void require(int condition, const char *operation) {
    if (!condition) {
        fprintf(stderr, "[DUNITFS-BENCH] FAIL %s\n", operation);
        exit(1);
    }
}

static uint64_t now_ns(void) {
    struct timespec now;
    require(clock_gettime(CLOCK_MONOTONIC, &now) == 0, "monotonic clock");
    return (uint64_t)now.tv_sec * 1000000000 + now.tv_nsec;
}

/* The musl wrappers cap each read and write at 4 KiB. Use native file I/O
 * to exercise the kernel's larger requests with the same file descriptors. */
static long transfer(long number, int fd, unsigned char *buffer, size_t bytes) {
    long result;
    __asm__ volatile("syscall" : "=a"(result)
                     : "a"(number), "D"((long)fd), "S"(buffer), "d"(bytes) : "rcx", "r11", "memory");
    return result;
}

static unsigned char expected_byte(unsigned lane, unsigned generation, size_t offset) {
    return (unsigned char)((offset * 17) ^ (offset >> 8) ^ (offset >> 16) ^ (lane * 113 + generation * 31));
}

static void fill_expected(unsigned lane, unsigned generation) {
    for (size_t i = 0; i < FILE_BYTES; ++i)
        expected[i] = expected_byte(lane, generation, i);
}

static void run_trial(int saving, unsigned lane, unsigned trial) {
    const size_t chunk = lane ? 65536 : 4096;
    const char *path = paths[lane];
    fill_expected(lane, saving ? trial : TRIALS - 1);
    if (!saving)
        memset(received, 0, sizeof received);

    int fd = open(path, saving ? O_WRONLY | O_CREAT : O_RDONLY, 0600);
    require(fd >= 0, "open test file");
    uint64_t start = now_ns();
    unsigned calls = 0;
    for (size_t offset = 0; offset < FILE_BYTES;) {
        size_t left = chunk - offset % chunk;
        long count = saving ? transfer(SYS_WRITE, fd, expected + offset, left)
                            : transfer(SYS_READ, fd, received + offset, left);
        if (count <= 0 || (size_t)count > left) {
            fprintf(stderr, "[DUNITFS-BENCH] FAIL %s chunk=%zu trial=%u offset=%zu result=%ld\n",
                    saving ? "write" : "read", chunk, trial, offset, count);
            exit(1);
        }
        offset += (size_t)count;
        ++calls;
    }
    uint64_t elapsed = now_ns() - start;
    uint64_t sync_ns = 0;
    if (saving) {
        start = now_ns();
        require(fsync(fd) == 0, "fsync written generation");
        sync_ns = now_ns() - start;
    } else {
        unsigned char tail;
        require(read(fd, &tail, 1) == 0, "verify EOF");
        require(memcmp(expected, received, FILE_BYTES) == 0, "verify persisted bytes");
    }
    require(close(fd) == 0, "close test file");
    char record[192];
    int length = snprintf(record, sizeof record,
                          "[DUNITFS-BENCH] mode=%s chunk=%zu trial=%u bytes=%u calls=%u ns=%llu fsync_ns=%llu\n",
                          saving ? "write" : "read", chunk, trial, (unsigned)FILE_BYTES, calls,
                          (unsigned long long)elapsed, (unsigned long long)sync_ns);
    require(length > 0 && (size_t)length < sizeof record && write(1, record, length) == length,
            "write timing record");
}

static void read_short(int fd, unsigned lane, size_t offset) {
    require(read(fd, received + lane * STREAM_BYTES + offset, SMALL_READ) == SMALL_READ,
            "read a complete short request");
}

static void run_streams(const int fds[2], int interleaved, unsigned trial) {
    for (unsigned lane = 0; lane < 2; ++lane)
        require(lseek(fds[lane], STREAM_START, SEEK_SET) == STREAM_START, "rewind stream");
    memset(received, 0, 2 * STREAM_BYTES);
    uint64_t start = now_ns();
    if (interleaved) {
        for (size_t offset = 0; offset < STREAM_BYTES; offset += SMALL_READ) {
            read_short(fds[0], 0, offset);
            read_short(fds[1], 1, offset);
        }
    } else {
        for (unsigned lane = 0; lane < 2; ++lane)
            for (size_t offset = 0; offset < STREAM_BYTES; offset += SMALL_READ)
                read_short(fds[lane], lane, offset);
    }
    uint64_t elapsed = now_ns() - start;
    for (unsigned lane = 0; lane < 2; ++lane)
        for (size_t offset = 0; offset < STREAM_BYTES; ++offset)
            require(received[lane * STREAM_BYTES + offset] == expected_byte(lane, TRIALS - 1, STREAM_START + offset),
                    "verify interleaved file bytes");
    char record[144];
    int length = snprintf(record, sizeof record,
        "[DUNITFS-READAHEAD] mode=%s trial=%u bytes=%u calls=%u ns=%llu\n",
        interleaved ? "interleaved" : "serial", trial, (unsigned)(2 * STREAM_BYTES),
        (unsigned)(2 * STREAM_BYTES / SMALL_READ), (unsigned long long)elapsed);
    require(length > 0 && (size_t)length < sizeof record && write(1, record, length) == length,
            "write read-ahead timing record");
}

static void verify_prefix(int fd, unsigned lane, const unsigned char *patch, size_t patch_size) {
    const size_t position = SMALL_READ - 3;
    unsigned char data[2 * SMALL_READ];
    require(lseek(fd, 0, SEEK_SET) == 0 && read(fd, data, sizeof data) == sizeof data,
            "read prefix for coherence check");
    for (size_t i = 0; i < sizeof data; ++i) {
        unsigned char value = i >= position && i < position + patch_size
            ? patch[i - position] : expected_byte(lane, TRIALS - 1, i);
        require(data[i] == value, "verify data across write and cache boundaries");
    }
}

static void check_coherence(const int fds[2]) {
    static const unsigned char patch[] = {5, 0, 7, 13, 99, 1, 90, 55, 71};
    unsigned char data[SMALL_READ];
    for (unsigned lane = 0; lane < 2; ++lane) {
        require(lseek(fds[lane], 0, SEEK_SET) == 0 && read(fds[lane], data, sizeof data) == sizeof data,
                "warm the cache before write");
    }
    int fd = open(paths[0], O_RDWR);
    require(fd >= 0 && lseek(fd, SMALL_READ - 3, SEEK_SET) == SMALL_READ - 3,
            "open a separate writer over populated cache");
    require(write(fd, patch, sizeof patch) == sizeof patch, "write across a sector boundary");
    verify_prefix(fds[0], 0, patch, sizeof patch);
    verify_prefix(fds[1], 1, NULL, 0);
    require(fsync(fd) == 0, "sync cross-sector patch");
    verify_prefix(fds[0], 0, patch, sizeof patch);
    verify_prefix(fds[1], 1, NULL, 0);
    require(ftruncate(fd, 0) == 0 && lseek(fd, 0, SEEK_SET) == 0, "free extents before reuse");
    memset(data, 0x4b, sizeof data);
    require(write(fd, data, sizeof data) == sizeof data, "regrow truncated file");
    require(lseek(fds[0], 0, SEEK_SET) == 0 && read(fds[0], received, sizeof data) == sizeof data,
            "read reused extent");
    require(memcmp(data, received, sizeof data) == 0 && read(fds[0], received, 1) == 0,
            "verify replacement data and EOF");
    verify_prefix(fds[1], 1, NULL, 0);
    require(fsync(fd) == 0 && close(fd) == 0, "sync and close writer");
}

static void run_readahead(void) {
    int fds[] = {open(paths[0], O_RDONLY), open(paths[1], O_RDONLY)};
    require(fds[0] >= 0 && fds[1] >= 0, "open prepared read-ahead files");
    for (unsigned trial = 0; trial < TRIALS; ++trial) {
        run_streams(fds, trial % 2, trial);
        run_streams(fds, 1 - trial % 2, trial);
    }
    check_coherence(fds);
    require(close(fds[0]) == 0 && close(fds[1]) == 0, "close both read streams");
    puts("[DUNITFS-READAHEAD] streams, patch, fsync and extent reuse verified");
}

enum { RESIZE_PREFIX = 1536 * 1024 + 17, RESIZE_GROWN = FILE_BYTES - 9, RESIZE_CHUNK = 65536 };
static const char resize_path[] = "/persist/op8-resize.dat";

static void verify_resize(int fd, size_t length) {
    struct stat st;
    require(fstat(fd, &st) == 0 && st.st_size == (off_t)length, "resize length");
    require(lseek(fd, 0, SEEK_SET) == 0, "rewind resized file");
    for (size_t offset = 0; offset < length;) {
        size_t remaining = length - offset;
        /* Request a full chunk at the unaligned EOF to exercise a short read. */
        size_t count = remaining < RESIZE_CHUNK ? remaining : RESIZE_CHUNK;
        size_t request = FILE_BYTES - offset >= RESIZE_CHUNK ? RESIZE_CHUNK : FILE_BYTES - offset;
        require(transfer(SYS_READ, fd, received + offset, request) == (long)count, "read resized file");
        offset += count;
    }
    require(read(fd, received, 1) == 0 && !memcmp(received, expected, length), "resize bytes and EOF");
}

static void run_resize(int saving) {
    int fd = open(resize_path, saving ? O_RDWR | O_CREAT : O_RDONLY, 0600);
    require(fd >= 0, "open resize file");
    if (!saving) {
        fill_expected(0, TRIALS - 1);
        memset(expected + RESIZE_PREFIX, 0, RESIZE_GROWN - RESIZE_PREFIX);
        verify_resize(fd, RESIZE_GROWN);
        errno = 0;
        require(ftruncate(fd, RESIZE_PREFIX) == -1 && errno == EACCES, "read-only resize denied");
        require(close(fd) == 0, "close resize reader");
        puts("[DUNITFS-RESIZE] reboot bytes and read-only fd verified");
        return;
    }

    for (unsigned trial = 0; trial < TRIALS; ++trial) {
        fill_expected(0, trial);
        require(lseek(fd, 0, SEEK_SET) == 0, "rewind preparation");
        for (size_t offset = 0; offset < FILE_BYTES; offset += RESIZE_CHUNK)
            require(transfer(SYS_WRITE, fd, expected + offset, RESIZE_CHUNK) == RESIZE_CHUNK,
                    "prepare resize bytes");
        require(fsync(fd) == 0, "sync original size");
        uint64_t start = now_ns();
        require(ftruncate(fd, RESIZE_PREFIX) == 0, "shrink file");
        uint64_t shrink = now_ns() - start;
        require(lseek(fd, 0, SEEK_CUR) == FILE_BYTES, "shrink preserves offset");
        verify_resize(fd, RESIZE_PREFIX);
        start = now_ns();
        require(ftruncate(fd, RESIZE_GROWN) == 0, "grow file");
        uint64_t grow = now_ns() - start;
        require(lseek(fd, 0, SEEK_CUR) == RESIZE_PREFIX, "growth preserves offset");
        require(fsync(fd) == 0, "sync resized file");
        memset(expected + RESIZE_PREFIX, 0, RESIZE_GROWN - RESIZE_PREFIX);
        verify_resize(fd, RESIZE_GROWN);
        char record[160];
        int size = snprintf(record, sizeof record,
            "[DUNITFS-RESIZE] trial=%u prefix=%u grown=%u shrink_ns=%llu grow_ns=%llu\n",
            trial, (unsigned)RESIZE_PREFIX, (unsigned)RESIZE_GROWN,
            (unsigned long long)shrink, (unsigned long long)grow);
        require(size > 0 && (size_t)size < sizeof record && write(1, record, size) == size,
                "write resize sample");
    }
    require(close(fd) == 0, "close resize writer");
    puts("[DUNITFS-RESIZE] prefix, zero extension and fsync verified");
}

int main(int argc, char **argv) {
    require(argc == 2 || (argc == 3 && !strcmp(argv[2], "profile")), "mode argument");
    if (!strcmp(argv[1], "readahead")) {
        require(argc == 2, "read-ahead mode argument");
        run_readahead();
        return 0;
    }
    if (!strcmp(argv[1], "resize-write") || !strcmp(argv[1], "resize-read")) {
        require(argc == 2, "resize mode argument");
        run_resize(!strcmp(argv[1], "resize-write"));
        return 0;
    }
    int saving = strcmp(argv[1], "write") == 0;
    require(saving || strcmp(argv[1], "read") == 0, "known mode");
    if (argc == 3)
        require(transfer(SYS_DEBUG_LOG, 12, NULL, 0) == 0, "start I/O profiler");
    for (unsigned trial = 0; trial < TRIALS; ++trial) {
        run_trial(saving, trial % 2, trial);
        run_trial(saving, 1 - trial % 2, trial);
    }
    if (argc == 3)
        require(transfer(SYS_DEBUG_LOG, 13, NULL, 0) == 0, "report I/O profiler");
    puts(saving ? "[DUNITFS-BENCH] writes synced" : "[DUNITFS-BENCH] persisted bytes verified");
    return 0;
}
