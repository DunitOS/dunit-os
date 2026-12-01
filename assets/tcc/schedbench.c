/* Fixed-work ready-queue and deadline-wakeup workload for smoke kernels. */
#include <dunit/syscall.h>
#include <pthread.h>
#include <sched.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <time.h>

enum { WORKERS = 8, SLICES = 128, ITERATIONS = 1024, TRIALS = 6, WAKES = 32 };

#define STR_INNER(x) #x
#define STR(x) STR_INNER(x)
extern long scheduler_profile(long selector);
__asm__(
    ".text\n"
    ".globl scheduler_profile\n"
    "scheduler_profile:\n"
    "mov $" STR(SYS_DEBUG_LOG) ", %rax\n"
    "syscall\n"
    "ret\n"
);

static pthread_barrier_t start;

struct job {
    unsigned id;
    uint64_t result;
};

static uint64_t now(void) {
    struct timespec value;
    if (clock_gettime(CLOCK_MONOTONIC, &value))
        return 0;
    return (uint64_t)value.tv_sec * 1000000000ull + value.tv_nsec;
}

static void *work(void *argument) {
    struct job *job = argument;
    int barrier = pthread_barrier_wait(&start);
    if (barrier != 0 && barrier != PTHREAD_BARRIER_SERIAL_THREAD)
        return job;
    volatile uint64_t sum = 0;
    for (unsigned slice = 0; slice < SLICES; ++slice) {
        for (unsigned step = 0; step < ITERATIONS; ++step)
            sum += job->id + slice * ITERATIONS + step;
        if (sched_yield())
            return job;
    }
    job->result = sum;
    return NULL;
}

static int trial(unsigned index, int profiled) {
    pthread_t workers[WORKERS];
    struct job jobs[WORKERS];
    if (pthread_barrier_init(&start, NULL, WORKERS + 1))
        return 1;
    for (unsigned i = 0; i < WORKERS; ++i) {
        jobs[i] = (struct job){i, 0};
        if (pthread_create(&workers[i], NULL, work, &jobs[i]))
            return 2;
    }
    uint64_t started = now();
    int barrier = pthread_barrier_wait(&start);
    if (barrier != 0 && barrier != PTHREAD_BARRIER_SERIAL_THREAD)
        return 3;
    uint64_t checksum = 0;
    const uint64_t count = SLICES * ITERATIONS;
    for (unsigned i = 0; i < WORKERS; ++i) {
        void *status;
        if (pthread_join(workers[i], &status) || status)
            return 4;
        if (jobs[i].result != count * (count - 1) / 2 + i * count)
            return 5;
        checksum += jobs[i].result;
    }
    uint64_t finished = now();
    if (!started || finished <= started || pthread_barrier_destroy(&start))
        return 6;
    printf("[SCHED-BENCH] profile=%d trial=%u span_ns=%llu checksum=%llu\n",
           profiled, index, (unsigned long long)(finished - started),
           (unsigned long long)checksum);
    return 0;
}

int main(int argc, char **argv) {
    int profiled = argc == 2 && !strcmp(argv[1], "profile");
    if (profiled && scheduler_profile(7))
        return 7;
    for (unsigned index = 0; index < TRIALS; ++index) {
        int error = trial(index, profiled);
        if (error)
            return error;
    }
    const struct timespec delay = { .tv_nsec = 1000000 };
    for (unsigned wake = 0; wake < WAKES; ++wake) {
        uint64_t started = now();
        if (nanosleep(&delay, NULL) || now() - started < (uint64_t)delay.tv_nsec)
            return 8;
    }
    if (profiled && scheduler_profile(8))
        return 9;
    printf("[SCHED-BENCH] profile=%d work and deadlines OK\n", profiled);
    return 0;
}
