/* Compare MemFS lookup latency with and without a concurrent DunitFS writer. */
#include <fcntl.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

enum { LOOKUPS = 8192, WRITES = 64, BLOCK_BYTES = 4096, TRIALS = 6 };
static const char lookup_file[] = "/tmp/op8-vfs-lookup";
static const char disk_file[] = "/persist/op8-vfs-writer";

struct Interval { uint64_t start, end; };
static struct Interval lookups[LOOKUPS];
static uint64_t durations[LOOKUPS], concurrent[LOOKUPS];

struct Writer {
    pthread_barrier_t start;
    struct Interval writes[WRITES];
    struct Interval stats[WRITES];
    int fd;
    unsigned char pattern;
};

static void require(int condition, const char *operation) {
    if (!condition) {
        fprintf(stderr, "[VFS-LOAD] FAIL %s\n", operation);
        exit(1);
    }
}

static uint64_t now_ns(void) {
    struct timespec value;
    require(clock_gettime(CLOCK_MONOTONIC, &value) == 0, "clock");
    return (uint64_t)value.tv_sec * 1000000000ull + value.tv_nsec;
}

static void rendezvous(pthread_barrier_t *barrier) {
    int result = pthread_barrier_wait(barrier);
    require(result == 0 || result == PTHREAD_BARRIER_SERIAL_THREAD, "start barrier");
}

static void *write_blocks(void *data) {
    struct Writer *writer = data;
    unsigned char buffer[BLOCK_BYTES];
    memset(buffer, writer->pattern, sizeof buffer);
    rendezvous(&writer->start);
    for (unsigned i = 0; i < WRITES; ++i) {
        writer->writes[i].start = now_ns();
        require(write(writer->fd, buffer, sizeof buffer) == sizeof buffer, "write block");
        writer->writes[i].end = now_ns();
    }
    return NULL;
}

static void *stat_disk(void *data) {
    struct Writer *writer = data;
    rendezvous(&writer->start);
    for (unsigned i = 0; i < WRITES; ++i) {
        struct stat status;
        writer->stats[i].start = now_ns();
        int result = stat(disk_file, &status);
        writer->stats[i].end = now_ns();
        require(result == 0 && S_ISREG(status.st_mode) && status.st_size >= 0
                && status.st_size <= WRITES * BLOCK_BYTES && status.st_size % BLOCK_BYTES == 0,
                "DunitFS stat while writing");
    }
    return NULL;
}

static void verify_blocks(int fd, unsigned char pattern) {
    unsigned char actual[BLOCK_BYTES], expected[BLOCK_BYTES];
    memset(expected, pattern, sizeof expected);
    require(fsync(fd) == 0, "sync written blocks");
    require(lseek(fd, 0, SEEK_SET) == 0, "rewind disk file");
    for (unsigned i = 0; i < WRITES; ++i) {
        require(read(fd, actual, sizeof actual) == sizeof actual, "read block");
        require(memcmp(actual, expected, sizeof actual) == 0, "verify written block");
    }
    require(read(fd, actual, 1) == 0, "verify EOF");
    require(lseek(fd, 0, SEEK_SET) == 0, "rewind for next trial");
}

static int compare_ns(const void *a, const void *b) {
    uint64_t left = *(const uint64_t *)a, right = *(const uint64_t *)b;
    return (left > right) - (left < right);
}

static uint64_t percentile(uint64_t *sorted, unsigned count, unsigned percent) {
    return count ? sorted[(count * percent + 99) / 100 - 1] : 0;
}

static unsigned overlaps(const struct Interval *calls, unsigned count, const struct Interval *writes,
                         uint64_t *timings) {
    unsigned hits = 0, next = 0;
    for (unsigned i = 0; i < count; ++i) {
        while (next < WRITES && writes[next].end <= calls[i].start)
            ++next;
        if (next < WRITES && writes[next].start < calls[i].end) {
            if (timings)
                timings[hits] = calls[i].end - calls[i].start;
            ++hits;
        }
    }
    return hits;
}

static void run_trial(int fd, int loaded, unsigned trial, int path_waiter) {
    struct Writer writer = {.fd = fd, .pattern = (unsigned char)(0x40 + trial)};
    pthread_t thread, stat_thread;
    if (loaded) {
        require(pthread_barrier_init(&writer.start, NULL, 2 + path_waiter) == 0, "initialize barrier");
        require(pthread_create(&thread, NULL, write_blocks, &writer) == 0, "start writer");
        if (path_waiter)
            require(pthread_create(&stat_thread, NULL, stat_disk, &writer) == 0, "start disk stat worker");
        rendezvous(&writer.start);
    }
    for (unsigned i = 0; i < LOOKUPS; ++i) {
        struct stat status;
        lookups[i].start = now_ns();
        int result = stat(lookup_file, &status);
        lookups[i].end = now_ns();
        require(result == 0 && S_ISREG(status.st_mode) && status.st_size == 1, "MemFS stat");
        durations[i] = lookups[i].end - lookups[i].start;
    }

    unsigned overlap = 0, waiter_overlap = 0;
    if (loaded) {
        require(pthread_join(thread, NULL) == 0, "join writer");
        if (path_waiter) {
            require(pthread_join(stat_thread, NULL) == 0, "join disk stat worker");
            waiter_overlap = overlaps(writer.stats, WRITES, writer.writes, NULL);
            require(waiter_overlap != 0, "overlap between DunitFS stat and write syscalls");
        }
        require(pthread_barrier_destroy(&writer.start) == 0, "destroy barrier");
        verify_blocks(fd, writer.pattern);
        overlap = overlaps(lookups, LOOKUPS, writer.writes, concurrent);
        require(overlap != 0, "overlap between lookup and write syscalls");
        qsort(concurrent, overlap, sizeof concurrent[0], compare_ns);
    }
    qsort(durations, LOOKUPS, sizeof durations[0], compare_ns);
    char record[256];
    int length = snprintf(record, sizeof record,
        "[VFS-LOAD] mode=%s trial=%u samples=%u overlap=%u p95_ns=%llu p99_ns=%llu max_ns=%llu overlap_p99_ns=%llu waiter_overlap=%u\n",
        loaded ? "loaded" : "idle", trial, (unsigned)LOOKUPS, overlap,
        (unsigned long long)percentile(durations, LOOKUPS, 95),
        (unsigned long long)percentile(durations, LOOKUPS, 99),
        (unsigned long long)durations[LOOKUPS - 1],
        (unsigned long long)percentile(concurrent, overlap, 99), waiter_overlap);
    require(length > 0 && (size_t)length < sizeof record && write(1, record, length) == length,
            "write timing record");
}

int main(int argc, char **argv) {
    int path_waiter = argc == 2 && strcmp(argv[1], "path-waiter") == 0;
    require(argc == 1 || path_waiter, "benchmark arguments");
    int lookup = open(lookup_file, O_WRONLY | O_CREAT | O_TRUNC, 0600);
    require(lookup >= 0 && write(lookup, "x", 1) == 1 && close(lookup) == 0, "seed MemFS file");
    int writer = open(disk_file, O_RDWR | O_CREAT | O_TRUNC, 0600);
    require(writer >= 0, "open disk file");
    for (unsigned trial = 0; trial < TRIALS; ++trial) {
        run_trial(writer, trial % 2, trial, path_waiter);
        run_trial(writer, 1 - trial % 2, trial, path_waiter);
    }
    require(close(writer) == 0 && unlink(disk_file) == 0 && unlink(lookup_file) == 0, "cleanup");
    puts("[VFS-LOAD] lookup and disk contents verified");
    return 0;
}
