#include <errno.h>
#include <inttypes.h>
#include <spawn.h>
#include <stdbool.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>

#include "disk_fixture_files.h"
#include "disk_ldso_fixture.h"

static const struct {
    const char *source;
    const char *target;
} payloads[] = {
    { "/app/musl_ldso", DISK_LDSO_DIR "/musl_ldso" },
    { "/app/musl_ldso_nopie", DISK_LDSO_DIR "/musl_ldso_nopie" },
    { "/system/lib/libdunit_test_dep.so", DISK_LDSO_DIR "/libdunit_test_dep.so" },
    { "/system/lib/libdunit_test_plugin.so", DISK_LDSO_DIR "/libdunit_test_plugin.so" },
};

static bool transfer(const char *source, const char *target, bool seed)
{
    struct disk_fingerprint result;
    if (!disk_fixture_file(source, target, seed, &result))
        return false;
    printf("[DISK-LDSO] %s %s bytes=%zu fnv1a64=%016" PRIx64 "\n",
           seed ? "saved" : "verified", target, result.bytes, result.hash);
    return true;
}

static bool run_installed(void)
{
    char *argv[] = { DISK_LDSO_DIR "/musl_ldso", DISK_LDSO_ARG, NULL };
    char *envp[] = { "LD_LIBRARY_PATH=" DISK_LDSO_DIR, NULL };
    pid_t pid;
    int rc = posix_spawn(&pid, argv[0], NULL, NULL, argv, envp);
    if (rc) {
        fprintf(stderr, "[DISK-LDSO] FAIL spawn %s: %s\n", argv[0], strerror(rc));
        return false;
    }
    int status = -1;
    if (waitpid(pid, &status, 0) != pid || !WIFEXITED(status) || WEXITSTATUS(status) != 0) {
        fprintf(stderr, "[DISK-LDSO] FAIL wait for %s status=%d\n", argv[0], status);
        return false;
    }
    printf("[DISK-LDSO] %s returned code=0\n", argv[0]);
    return true;
}

int main(int argc, char **argv)
{
    if (argc != 2 || (strcmp(argv[1], "seed") && strcmp(argv[1], "verify"))) {
        fputs("usage: musl_disk_ldso seed|verify\n", stderr);
        return 1;
    }
    bool seed = !strcmp(argv[1], "seed");
    if (seed && mkdir(DISK_LDSO_DIR, 0755) != 0) {
        perror(DISK_LDSO_DIR);
        return 1;
    }
    for (size_t i = 0; i < sizeof payloads / sizeof payloads[0]; ++i) {
        if (!transfer(payloads[i].source, payloads[i].target, seed)) {
            fprintf(stderr, "[DISK-LDSO] FAIL %s %s\n", argv[1], payloads[i].target);
            return 1;
        }
    }
    if (seed)
        return 0;
    return run_installed() ? 0 : 1;
}
