/* Fixed work and independent job capacity, with checked sums per lane. */
#include <dunit/syscall.h>
#include <inttypes.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

enum { LANES = 8, STEPS = 1 << 24, SLICES = 2, TRIALS = 6 };

struct slice {
    uint64_t start, end;
    long cpu_start, cpu_end;
};

struct lane {
    unsigned index;
    int trace;
    uint64_t sum;
    struct slice slices[SLICES];
};

static pthread_barrier_t ready;

static void require(int ok, const char *what) {
    if (!ok) {
        fprintf(stderr, "[SMP-SCALING] FAIL %s\n", what);
        exit(1);
    }
}

static uint64_t now(void) {
    struct timespec stamp;
    require(clock_gettime(CLOCK_MONOTONIC, &stamp) == 0, "clock");
    return (uint64_t)stamp.tv_sec * 1000000000ull + stamp.tv_nsec;
}

static long cpu_index(int trace) {
    if (!trace)
        return -1;
    long result;
    __asm__ volatile("syscall" : "=a"(result) : "a"(SYS_DEBUG_LOG), "D"(6L)
                     : "rcx", "r11", "memory");
    return result;
}

static void release(void) {
    int status = pthread_barrier_wait(&ready);
    require(status == 0 || status == PTHREAD_BARRIER_SERIAL_THREAD, "barrier wait");
}

static void *calculate(void *argument) {
    struct lane *lane = argument;
    unsigned first = lane->index * STEPS;
    release();
    for (unsigned i = 0; i < SLICES; ++i) {
        struct slice *slice = &lane->slices[i];
        const unsigned end = first + STEPS / SLICES;
        slice->cpu_start = cpu_index(lane->trace);
        slice->start = now();
        uint64_t sum = 0;
        for (; first < end; ++first)
            sum += first + ((first ^ (first >> 3)) & 255u);
        slice->end = now();
        slice->cpu_end = cpu_index(lane->trace);
        lane->sum += sum;
    }
    return NULL;
}

static uint64_t expected(unsigned lane) {
    const uint64_t first = (uint64_t)lane * STEPS;
    // The low byte of (i ^ (i >> 3)) is balanced over each 2048 terms.
    return (uint64_t)STEPS * (2 * first + STEPS - 1 + 255) / 2;
}

static void record(const char *line, int size, size_t capacity) {
    require(size > 0 && (size_t)size < capacity && write(1, line, size) == size, "record");
}

static void trial(const char *scene, unsigned index, unsigned workers, int trace) {
    struct lane jobs[LANES] = {0};
    pthread_t threads[LANES];
    require(pthread_barrier_init(&ready, NULL, workers + 1) == 0, "barrier init");
    for (unsigned i = 0; i < workers; ++i) {
        jobs[i].index = i;
        jobs[i].trace = trace;
        require(pthread_create(&threads[i], NULL, calculate, &jobs[i]) == 0, "create worker");
    }
    uint64_t started = now();
    release();
    for (unsigned i = 0; i < workers; ++i) {
        void *status;
        require(pthread_join(threads[i], &status) == 0 && !status, "join worker");
    }
    uint64_t ended = now();
    require(pthread_barrier_destroy(&ready) == 0, "barrier destroy");

    char line[224];
    int size = snprintf(line, sizeof line,
        "[SMP-SCALING] scene=%s trial=%u workers=%u work=%u begin=%" PRIu64 " end=%" PRIu64 "\n",
        scene, index, workers, workers * STEPS, started, ended);
    record(line, size, sizeof line);
    for (unsigned i = 0; i < workers; ++i) {
        require(jobs[i].sum == expected(i), "lane checksum");
        const struct slice *a = &jobs[i].slices[0], *b = &jobs[i].slices[1];
        size = snprintf(line, sizeof line,
            "[SMP-LANE] lane=%u sum=%" PRIu64 " a=%" PRIu64 ",%" PRIu64 ",%ld,%ld b=%" PRIu64 ",%" PRIu64 ",%ld,%ld\n",
            i, jobs[i].sum, a->start, a->end, a->cpu_start, a->cpu_end,
            b->start, b->end, b->cpu_start, b->cpu_end);
        record(line, size, sizeof line);
    }
}

int main(int argc, char **argv) {
    require(argc == 2 || argc == 3, "workers argument");
    char *end;
    unsigned long workers = strtoul(argv[1], &end, 10);
    require(!*end && workers && workers <= LANES, "worker count");
    require(argc == 2 || strcmp(argv[2], "plain") == 0, "trace argument");
    for (unsigned i = 0; i < TRIALS; ++i) {
        trial("fixed", i, LANES, argc == 2);
        trial("jobs", i, workers, argc == 2);
    }
    puts("[SMP-SCALING] all checks passed");
    return 0;
}
