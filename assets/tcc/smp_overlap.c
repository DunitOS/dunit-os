/* Run with "single" to verify the same work on a one-vCPU guest. */
#include <dunit/syscall.h>
#include <errno.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#define TOTAL 4194304u
#define CHECKSUM 9007160971231232ull
#define CONTEXT_WORKERS 6
#define CONTEXT_ROUNDS 64

struct worker {
    unsigned first;
    uint64_t start, end, sum;
    long cpu_before, cpu_after;
};

static pthread_barrier_t ready;

#define STRINGIFY_INNER(value) #value
#define STRINGIFY(value) STRINGIFY_INNER(value)
extern long cpu_index(void);
extern int context_yield(uint64_t cookie);
__asm__(
    ".text\n"
    ".globl cpu_index\n"
    "cpu_index:\n"
    "mov $" STRINGIFY(SYS_DEBUG_LOG) ", %rax\n"
    "mov $6, %rdi\n"
    "syscall\n"
    "ret\n"
    ".globl context_yield\n"
    "context_yield:\n"
    "push %r12\n"
    "push %rdi\n"
    "mov %rdi, %r12\n"
    "movq %rdi, %xmm7\n"
    "mov $" STRINGIFY(SYS_YIELD) ", %rax\n"
    "syscall\n"
    "pop %rdi\n"
    "movq %xmm7, %rdx\n"
    "xor %rdi, %r12\n"
    "xor %rdi, %rdx\n"
    "or %rdx, %rax\n"
    "or %r12, %rax\n"
    "test %rax, %rax\n"
    "setne %al\n"
    "movzbl %al, %eax\n"
    "pop %r12\n"
    "ret\n"
);

static uint64_t monotonic_ns(void) {
    struct timespec stamp;
    if (clock_gettime(CLOCK_MONOTONIC, &stamp))
        return 0;
    return (uint64_t)stamp.tv_sec * 1000000000ull + stamp.tv_nsec;
}

static void *calculate(void *arg) {
    struct worker *work = arg;
    pthread_barrier_wait(&ready);
    errno = 130 + (work->first != 0);
    work->cpu_before = cpu_index();
    work->start = monotonic_ns();
    uint64_t sum = 0;
    for (unsigned i = work->first; i < work->first + TOTAL / 2; ++i)
        sum += ((uint32_t)(i * 1664525u + 1013904223u)) ^ (i >> 7);
    work->end = monotonic_ns();
    work->cpu_after = cpu_index();
    work->sum = sum;
    if (errno != 130 + (work->first != 0))
        return arg;
    return NULL;
}

static int run_trial(unsigned trial, int single) {
    struct worker work[2] = {{0}, {TOTAL / 2}};
    pthread_t workers[2];
    if (pthread_barrier_init(&ready, NULL, 2))
        return -1;
    for (int i = 0; i < 2; ++i)
        if (pthread_create(&workers[i], NULL, calculate, &work[i]))
            return -2;
    for (int i = 0; i < 2; ++i) {
        void *result = NULL;
        int error = pthread_join(workers[i], &result);
        if (error || result) {
            printf("[SMP-OVERLAP] join error=%d result=%p\n", error, result);
            return -3;
        }
        if (work[i].cpu_before < 0 || work[i].cpu_before > 63 ||
            work[i].cpu_after < 0 || work[i].cpu_after > 63 ||
            !work[i].start || work[i].end <= work[i].start)
            return -4;
    }
    pthread_barrier_destroy(&ready);
    if (work[0].sum + work[1].sum != CHECKSUM)
        return -5;
    printf("[SMP-OVERLAP] trial=%u cpus=%ld,%ld final_cpus=%ld,%ld start=%llu,%llu end=%llu,%llu checksum=%llu\n",
           trial, work[0].cpu_before, work[1].cpu_before,
           work[0].cpu_after, work[1].cpu_after,
           (unsigned long long)work[0].start, (unsigned long long)work[1].start,
           (unsigned long long)work[0].end, (unsigned long long)work[1].end,
           (unsigned long long)CHECKSUM);
    if (single)
        return work[0].cpu_before || work[1].cpu_before ||
            work[0].cpu_after || work[1].cpu_after ? -6 : 1;
    return work[0].cpu_before == work[0].cpu_after &&
        work[1].cpu_before == work[1].cpu_after &&
        work[0].cpu_before != work[1].cpu_before &&
        work[0].end > work[1].start && work[1].end > work[0].start;
}

struct context_worker {
    int cookie;
    unsigned migrations;
};

static void *check_context(void *arg) {
    struct context_worker *work = arg;
    errno = work->cookie;
    for (unsigned round = 0; round < CONTEXT_ROUNDS; ++round) {
        long before = cpu_index();
        uint64_t cookie = ((uint64_t)work->cookie << 32) | round;
        if (context_yield(cookie) || errno != work->cookie)
            return arg;
        work->migrations += before != cpu_index();
    }
    return NULL;
}

static int verify_contexts(int single) {
    struct context_worker work[CONTEXT_WORKERS] = {0};
    pthread_t threads[CONTEXT_WORKERS];
    for (int i = 0; i < CONTEXT_WORKERS; ++i) {
        work[i].cookie = 200 + i;
        if (pthread_create(&threads[i], NULL, check_context, &work[i]))
            return 8;
    }
    unsigned migrations = 0;
    for (int i = 0; i < CONTEXT_WORKERS; ++i) {
        void *result;
        if (pthread_join(threads[i], &result) || result)
            return 9;
        migrations += work[i].migrations;
    }
    if (single ? migrations != 0 : migrations == 0)
        return 10;
    printf("[SMP-CONTEXT] migrations=%u GPR SIMD TLS OK\n", migrations);
    return 0;
}

int main(int argc, char **argv) {
    int single = argc == 2 && !strcmp(argv[1], "single");
    int observed = 0;
    for (unsigned trial = 0; trial < 6; ++trial) {
        int result = run_trial(trial, single);
        if (result < 0)
            return -result;
        observed |= result;
    }
    if (!observed)
        return 7;
    puts(single ? "[SMP-OVERLAP] single CPU checked work OK"
                : "[SMP-OVERLAP] checked work overlapped on different CPUs OK");
    return verify_contexts(single);
}
