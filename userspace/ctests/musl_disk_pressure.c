#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <spawn.h>
#include <stdbool.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <time.h>

#include "disk_fixture_files.h"
#include "disk_pressure_fixture.h"
#include "system_stats_fixture.h"

enum {
    PAGE_BYTES = 4096,
    PRESSURE_HEADROOM_BYTES = 64 * 1024 * 1024,
    PRESSURE_MIN_BYTES = 32 * 1024 * 1024,
    PRESSURE_MAX_BYTES = 384 * 1024 * 1024,
};

struct worker {
    pid_t pid;
    int gate;
    int report;
};

static bool start_worker(struct worker *worker)
{
    int gate[2], report[2];
    if (pipe2(gate, O_CLOEXEC) != 0)
        return false;
    if (pipe2(report, O_CLOEXEC) != 0) {
        close(gate[0]);
        close(gate[1]);
        return false;
    }

    posix_spawn_file_actions_t actions;
    int rc = posix_spawn_file_actions_init(&actions);
    if (rc == 0) {
        rc = posix_spawn_file_actions_adddup2(&actions, gate[0], STDIN_FILENO);
        if (rc == 0)
            rc = posix_spawn_file_actions_adddup2(&actions, report[1], STDOUT_FILENO);
        if (rc == 0) {
            char *argv[] = { DISK_PRESSURE_ELF_PATH, NULL };
            rc = posix_spawn(&worker->pid, argv[0], &actions, NULL, argv, NULL);
        }
        posix_spawn_file_actions_destroy(&actions);
    }
    close(gate[0]);
    close(report[1]);
    if (rc != 0) {
        close(gate[1]);
        close(report[0]);
        errno = rc;
        return false;
    }
    worker->gate = gate[1];
    worker->report = report[0];
    return true;
}

static uint64_t expected_hash(unsigned char first, unsigned char last)
{
    uint64_t hash = FIXTURE_FNV_OFFSET;
    for (size_t i = 0; i < DISK_PRESSURE_PAYLOAD_BYTES / 2; ++i)
        hash = (hash ^ first) * FIXTURE_FNV_PRIME;
    for (size_t i = 0; i < DISK_PRESSURE_PAYLOAD_BYTES / 2; ++i)
        hash = (hash ^ last) * FIXTURE_FNV_PRIME;
    return hash;
}

static bool expect_hash(const struct worker *worker, uint64_t expected)
{
    uint64_t actual;
    return disk_pressure_can_read(worker->report)
           && read(worker->report, &actual, sizeof actual) == (ssize_t)sizeof actual
           && actual == expected;
}

static bool finish_worker(struct worker *worker, bool release)
{
    if (worker->pid <= 0)
        return false;
    bool sent = !release || write(worker->gate, "X", 1) == 1;
    close(worker->gate);
    close(worker->report);
    int status;
    return waitpid(worker->pid, &status, 0) == worker->pid
           && WIFEXITED(status) && WEXITSTATUS(status) == 0 && sent;
}

static uint64_t ns(struct timespec time)
{
    return (uint64_t)time.tv_sec * UINT64_C(1000000000) + (uint64_t)time.tv_nsec;
}

static bool run_pair(const char *mode)
{
    struct worker children[2] = {0};
    struct dunit_system_stats baseline, first, both, reaped;
    struct timespec start, ready;
    uint64_t elf = expected_hash(DISK_PRESSURE_ELF_FIRST_BYTE, DISK_PRESSURE_ELF_LAST_BYTE);
    uint64_t dso = expected_hash(DISK_PRESSURE_DSO_FIRST_BYTE, DISK_PRESSURE_DSO_LAST_BYTE);
    const char *phase = "start workers";
    bool ok = false;
    if (clock_gettime(CLOCK_MONOTONIC, &start) != 0
        || !start_worker(&children[0]) || !start_worker(&children[1]))
        goto finish;

    phase = "PIE payload";
    if (!expect_hash(&children[0], elf) || !expect_hash(&children[1], elf)
        || dunit_get_stats(&baseline) != 0)
        goto finish;

    phase = "first DSO payload";
    if (write(children[0].gate, "L", 1) != 1 || !expect_hash(&children[0], dso)
        || dunit_get_stats(&first) != 0)
        goto finish;

    phase = "second DSO payload";
    if (write(children[1].gate, "L", 1) != 1 || !expect_hash(&children[1], dso)
        || dunit_get_stats(&both) != 0 || clock_gettime(CLOCK_MONOTONIC, &ready) != 0)
        goto finish;

    phase = "worker overlap";
    if (waitpid(children[0].pid, NULL, WNOHANG) != 0 || waitpid(children[1].pid, NULL, WNOHANG) != 0)
        goto finish;
    printf("[DISK-PRESSURE] %s overlap first_pid=%d second_pid=%d elf=%016" PRIx64
           " dso=%016" PRIx64 " ready_ns=%" PRIu64 "\n",
           mode, children[0].pid, children[1].pid, elf, dso, ns(ready) - ns(start));
    printf("[DISK-PRESSURE] %s dso pmm_free_before=%" PRIu64 " first=%" PRIu64 " both=%" PRIu64 "\n",
           mode, baseline.pmm_free_bytes, first.pmm_free_bytes, both.pmm_free_bytes);
    phase = "DSO page sharing";
    if (baseline.pmm_free_bytes < first.pmm_free_bytes + DISK_PRESSURE_PAYLOAD_BYTES
        || first.pmm_free_bytes >= both.pmm_free_bytes + DISK_PRESSURE_PAYLOAD_BYTES / 2)
        goto finish;

    ok = true;
finish:
    for (size_t i = 0; i < 2; ++i) {
        if (!finish_worker(&children[i], ok) && ok) {
            phase = "worker exit";
            ok = false;
        }
    }
    if (ok) {
        phase = "worker memory reclaim";
        ok = dunit_get_stats(&reaped) == 0
             && reaped.pmm_free_bytes >= both.pmm_free_bytes + 2 * DISK_PRESSURE_PAYLOAD_BYTES;
        if (ok)
            printf("[DISK-PRESSURE] %s reaped pmm_free_bytes=%" PRIu64 "\n",
                   mode, reaped.pmm_free_bytes);
    }
    if (!ok)
        fprintf(stderr, "[DISK-PRESSURE] FAIL %s at %s errno=%d\n", mode, phase, errno);
    return ok;
}

static bool transfer_files(bool seed)
{
    static const char *const source[] = {
        "/app/" DISK_PRESSURE_WORKER, "/system/lib/" DISK_PRESSURE_DSO,
    };
    static const char *const target[] = { DISK_PRESSURE_ELF_PATH, DISK_PRESSURE_DSO_PATH };
    if (seed && mkdir(DISK_PRESSURE_DIR, 0755) != 0) {
        perror(DISK_PRESSURE_DIR);
        return false;
    }
    for (size_t i = 0; i < sizeof source / sizeof source[0]; ++i) {
        struct disk_fingerprint result;
        if (!disk_fixture_file(source[i], target[i], seed, &result)
            || result.bytes < DISK_PRESSURE_PAYLOAD_BYTES) {
            fprintf(stderr, "[DISK-PRESSURE] FAIL copy or verify %s\n", target[i]);
            return false;
        }
        printf("[DISK-PRESSURE] %s %s bytes=%zu fnv1a64=%016" PRIx64 "\n",
               seed ? "saved" : "verified", target[i], result.bytes, result.hash);
    }
    return true;
}

int main(int argc, char **argv)
{
    if (argc != 2 || (strcmp(argv[1], "seed") && strcmp(argv[1], "verify") && strcmp(argv[1], "pressure"))) {
        fputs("usage: musl_disk_pressure seed|verify|pressure\n", stderr);
        return 1;
    }
    bool seed = !strcmp(argv[1], "seed");
    if (!transfer_files(seed))
        return 1;
    if (seed)
        return 0;
    if (!strcmp(argv[1], "verify"))
        return run_pair(argv[1]) ? 0 : 1;

    struct dunit_system_stats before, loaded, before_unmap, freed;
    if (dunit_get_stats(&before) != 0
        || before.pmm_free_bytes < PRESSURE_HEADROOM_BYTES + PRESSURE_MIN_BYTES) {
        fputs("[DISK-PRESSURE] FAIL insufficient guest RAM for pressure fixture\n", stderr);
        return 1;
    }
    size_t pressure_bytes = before.pmm_free_bytes - PRESSURE_HEADROOM_BYTES;
    if (pressure_bytes > PRESSURE_MAX_BYTES)
        pressure_bytes = PRESSURE_MAX_BYTES;
    pressure_bytes &= ~(size_t)(PAGE_BYTES - 1);
    volatile unsigned char *pressure = mmap(NULL, pressure_bytes, PROT_READ | PROT_WRITE,
                                            MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (pressure == MAP_FAILED) {
        perror("pressure mmap");
        return 1;
    }
    for (size_t i = 0; i < pressure_bytes; i += PAGE_BYTES)
        pressure[i] = (unsigned char)(i / PAGE_BYTES);
    bool ok = dunit_get_stats(&loaded) == 0
              && before.pmm_free_bytes >= loaded.pmm_free_bytes + pressure_bytes;
    if (ok) {
        printf("[DISK-PRESSURE] anonymous_bytes=%zu free_before=%" PRIu64 " free_loaded=%" PRIu64 "\n",
               pressure_bytes, before.pmm_free_bytes, loaded.pmm_free_bytes);
        ok = run_pair(argv[1]);
    }
    ok = ok && dunit_get_stats(&before_unmap) == 0;
    if (munmap((void *)pressure, pressure_bytes) != 0 || !ok || dunit_get_stats(&freed) != 0
        || freed.pmm_free_bytes < before_unmap.pmm_free_bytes + pressure_bytes) {
        fputs("[DISK-PRESSURE] FAIL anonymous pressure or reclaim\n", stderr);
        return 1;
    }
    printf("[DISK-PRESSURE] anonymous pressure reclaimed free_before_unmap=%" PRIu64
           " free_after_unmap=%" PRIu64 "\n", before_unmap.pmm_free_bytes, freed.pmm_free_bytes);
    return 0;
}
