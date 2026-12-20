/* Private installed-System benchmark; not packaged in release images. */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <fcntl.h>
#include <inttypes.h>
#include <spawn.h>
#include <stdbool.h>
#include <stdlib.h>
#include <sys/mman.h>
#include <sys/wait.h>
#include <time.h>

#include "disk_fixture_files.h"
#include "disk_pressure_fixture.h"
#include "system_stats_fixture.h"

#define WORKER "/system/bin/dso_p2_worker"
#define DSO_A "/system/lib/libdunit_p2_pressure.so"
#define DSO_B "/system/lib/libdunit_p2_pressure_copy.so"

#ifdef P2_WORKER

static const unsigned char payload[DISK_PRESSURE_PAYLOAD_BYTES] = {
    [0 ... DISK_PRESSURE_PAYLOAD_BYTES / 2 - 1] = DISK_PRESSURE_ELF_FIRST_BYTE,
    [DISK_PRESSURE_PAYLOAD_BYTES / 2 ... DISK_PRESSURE_PAYLOAD_BYTES - 1] = DISK_PRESSURE_ELF_LAST_BYTE,
};

static bool receive(char expected)
{
    char actual;
    return disk_pressure_can_read(STDIN_FILENO)
           && read(STDIN_FILENO, &actual, 1) == 1 && actual == expected;
}

static bool report_hash(uint64_t hash)
{
    return write(STDOUT_FILENO, &hash, sizeof hash) == (ssize_t)sizeof hash;
}

int main(int argc, char **argv)
{
    if (argc != 2 || (strcmp(argv[1], DSO_A) && strcmp(argv[1], DSO_B)))
        return 2;
    if (!report_hash(disk_hash(FIXTURE_FNV_OFFSET, payload, sizeof payload)) || !receive('L'))
        return 1;

    void *dso = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
    if (!dso)
        return 1;
    uint64_t (*hash)(void) = (uint64_t (*)(void))dlsym(dso, "disk_pressure_dso_hash");
    Dl_info info = {0};
    bool ok = hash && dladdr((void *)hash, &info) && info.dli_fname
              && !strcmp(info.dli_fname, argv[1]) && report_hash(hash()) && receive('X');
    return dlclose(dso) == 0 && ok ? 0 : 1;
}

#else

enum {
    PAGE_BYTES = 4096,
    PRESSURE_BYTES = 256 * 1024 * 1024,
    HEADROOM_BYTES = 64 * 1024 * 1024,
};

struct worker {
    pid_t pid;
    int gate, report;
};

static bool start_worker(struct worker *worker, const char *dso)
{
    int gate[2], report[2];
    if (pipe2(gate, O_CLOEXEC) != 0)
        return false;
    bool ok = false;
    if (pipe2(report, O_CLOEXEC) == 0) {
        posix_spawn_file_actions_t actions;
        if (posix_spawn_file_actions_init(&actions) == 0) {
            char *argv[] = {WORKER, (char *)dso, NULL};
            ok = posix_spawn_file_actions_adddup2(&actions, gate[0], STDIN_FILENO) == 0
                 && posix_spawn_file_actions_adddup2(&actions, report[1], STDOUT_FILENO) == 0
                 && posix_spawn(&worker->pid, argv[0], &actions, NULL, argv, NULL) == 0;
            posix_spawn_file_actions_destroy(&actions);
        }
        close(report[1]);
        if (ok)
            worker->report = report[0];
        else
            close(report[0]);
    }
    close(gate[0]);
    if (ok)
        worker->gate = gate[1];
    else
        close(gate[1]);
    return ok;
}

static bool finish(struct worker *worker, bool release)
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

static bool expect_hash(const struct worker *worker, uint64_t expected)
{
    uint64_t actual;
    return disk_pressure_can_read(worker->report)
           && read(worker->report, &actual, sizeof actual) == (ssize_t)sizeof actual
           && actual == expected;
}

static uint64_t payload_hash(unsigned char first, unsigned char second)
{
    uint64_t hash = FIXTURE_FNV_OFFSET;
    for (size_t i = 0; i < DISK_PRESSURE_PAYLOAD_BYTES; ++i)
        hash = (hash ^ (i < DISK_PRESSURE_PAYLOAD_BYTES / 2 ? first : second)) * FIXTURE_FNV_PRIME;
    return hash;
}

static bool stamp(uint64_t *ns)
{
    struct timespec value;
    if (clock_gettime(CLOCK_MONOTONIC, &value) != 0)
        return false;
    *ns = (uint64_t)value.tv_sec * UINT64_C(1000000000) + (uint64_t)value.tv_nsec;
    return true;
}

static bool free_bytes(uint64_t *value)
{
    struct dunit_system_stats stats;
    if (dunit_get_stats(&stats) != 0 || !stats.pmm_total_bytes)
        return false;
    *value = stats.pmm_free_bytes;
    return true;
}

static bool emit(const char *line, int length, size_t capacity)
{
    // One small native write; the GUI/shell mirror may repeat an exact record.
    return length > 0 && (size_t)length < capacity
           && write(STDOUT_FILENO, line, (size_t)length) == length;
}

static bool run_pair(const char *id, const char *phase, bool distinct, bool together)
{
    struct worker children[2] = {0};
    const uint64_t elf = payload_hash(DISK_PRESSURE_ELF_FIRST_BYTE, DISK_PRESSURE_ELF_LAST_BYTE);
    const uint64_t dso = payload_hash(DISK_PRESSURE_DSO_FIRST_BYTE, DISK_PRESSURE_DSO_LAST_BYTE);
    uint64_t start, started, first = 0, both, before, pmm_first = 0, pmm_both, reaped;
    bool ok = false;
    if (!stamp(&start) || !start_worker(&children[0], DSO_A)
        || !start_worker(&children[1], distinct ? DSO_B : DSO_A)
        || !expect_hash(&children[0], elf) || !expect_hash(&children[1], elf)
        || !stamp(&started) || !free_bytes(&before)
        || write(children[0].gate, "L", 1) != 1)
        goto cleanup;

    if (!together && (!expect_hash(&children[0], dso) || !stamp(&first)
                      || !free_bytes(&pmm_first)))
        goto cleanup;
    if (write(children[1].gate, "L", 1) != 1
        || (together && !expect_hash(&children[0], dso))
        || !expect_hash(&children[1], dso) || !stamp(&both) || !free_bytes(&pmm_both)
        || started < start || both < started || (!together && (first < started || both < first)))
        goto cleanup;
    ok = waitpid(children[0].pid, NULL, WNOHANG) == 0
         && waitpid(children[1].pid, NULL, WNOHANG) == 0;

cleanup:
    for (size_t i = 0; i < 2; ++i)
        if (!finish(&children[i], ok))
            ok = false;
    if (!ok || !free_bytes(&reaped))
        return false;
    char line[256];
    return emit(line, snprintf(line, sizeof line,
        "[DSO-P2] %s %s %d %d %016" PRIx64 " %016" PRIx64 " %" PRIu64 " %" PRIu64
        " %" PRIu64 " %" PRIu64 " %" PRIu64 " %" PRIu64 " %" PRIu64 "\n",
        id, phase, (int)children[0].pid, (int)children[1].pid, elf, dso,
        started - start, together ? 0 : first - started, both - started,
        before, pmm_first, pmm_both, reaped), sizeof line);
}

int main(int argc, char **argv)
{
    if (argc != 5 || strlen(argv[1]) != 5 || argv[1][0] != 'r'
        || strspn(argv[1] + 1, "0123456789") != 4
        || (strcmp(argv[2], "same") && strcmp(argv[2], "distinct"))
        || (strcmp(argv[3], "idle") && strcmp(argv[3], "pressure"))
        || (strcmp(argv[4], "serial") && strcmp(argv[4], "pair")))
        return 2;
    bool distinct = !strcmp(argv[2], "distinct"), together = !strcmp(argv[4], "pair");
    const size_t pressure_size = strcmp(argv[3], "idle") ? PRESSURE_BYTES : 0;
    volatile unsigned char *pressure = NULL;
    uint64_t initial, loaded, before_unmap, released;
    char line[256];
    bool ok = false;
    if (!free_bytes(&initial) || (pressure_size && initial < pressure_size + HEADROOM_BYTES))
        goto cleanup;
    if (pressure_size) {
        pressure = mmap(NULL, pressure_size, PROT_READ | PROT_WRITE,
                        MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
        if (pressure == MAP_FAILED) {
            pressure = NULL;
            goto cleanup;
        }
        for (size_t i = 0; i < pressure_size; i += PAGE_BYTES)
            pressure[i] = (unsigned char)(i / PAGE_BYTES);
    }
    if (!free_bytes(&loaded)
        || !emit(line, snprintf(line, sizeof line,
                 "[DSO-P2] %s begin %s %s %s %zu %" PRIu64 " %" PRIu64 "\n",
                 argv[1], argv[2], argv[3], argv[4], pressure_size, initial, loaded), sizeof line)
        || !run_pair(argv[1], "guest-cold", distinct, together)
        || !run_pair(argv[1], "post-prime", distinct, together))
        goto cleanup;
    for (size_t i = 0; i < pressure_size; i += PAGE_BYTES)
        if (pressure[i] != (unsigned char)(i / PAGE_BYTES))
            goto cleanup;
    if (!free_bytes(&before_unmap))
        goto cleanup;
    if (pressure && munmap((void *)pressure, pressure_size) != 0)
        goto cleanup;
    pressure = NULL;
    if (!free_bytes(&released))
        goto cleanup;
    ok = emit(line, snprintf(line, sizeof line,
              "[DSO-P2] %s done %" PRIu64 " %" PRIu64 "\n",
              argv[1], before_unmap, released), sizeof line);

cleanup:
    if (pressure)
        (void)munmap((void *)pressure, pressure_size);
    if (!ok)
        (void)fprintf(stderr, "[DSO-P2] FAIL %s (pressure, integrity, two-live or exit check)\n", argv[1]);
    return ok ? 0 : 1;
}
#endif
