/* Static native supervisor for the installed read-only System fixture. The
 * interactive dsh displays child text but does not expose its wait status. */
#include <errno.h>
#include <fcntl.h>
#include <spawn.h>
#include <stdbool.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>

#include "system_ldso_fixture.h"

#define MARK "[SYSTEM-LDSO-CHECK] "

static bool present_readonly(const char *path)
{
    struct stat status;
    if (stat(path, &status) || !S_ISREG(status.st_mode) || status.st_size == 0) {
        fprintf(stderr, MARK "FAIL expected file %s errno=%d\n", path, errno);
        return false;
    }
    /* Do not truncate or attempt a write, even if the VFS erroneously allows
     * opening System files in write mode. */
    int fd = open(path, O_WRONLY);
    if (fd >= 0) {
        close(fd);
        fprintf(stderr, MARK "FAIL writable System file %s\n", path);
        return false;
    }
    if (errno != EACCES && errno != EROFS) {
        fprintf(stderr, MARK "FAIL unexpected write-open errno for %s: %d\n", path, errno);
        return false;
    }
    return true;
}

static bool absent(const char *path)
{
    struct stat status;
    if (stat(path, &status) != 0 && errno == ENOENT)
        return true;
    fprintf(stderr, MARK "FAIL expected absent path %s errno=%d\n", path, errno);
    return false;
}

int main(int argc, char **argv)
{
    if (argc != 2 || (strcmp(argv[1], "run") && strcmp(argv[1], "missing-needed") &&
                      strcmp(argv[1], "missing-interp"))) {
        fputs(MARK "FAIL usage: dunit_system_ldso_check run|missing-needed|missing-interp\n", stderr);
        return 2;
    }
    bool missing = !strcmp(argv[1], "missing-needed");
    bool missing_interp = !strcmp(argv[1], "missing-interp");
    if (!absent("/persist/ldso") || !absent("/app/musl_ldso") || !absent("/app/musl_ldso_nopie"))
        return 1;
    const char *fixed_files[] = { SYSTEM_LDSO_PIE, SYSTEM_LDSO_EXEC, SYSTEM_LDSO_LIBC, SYSTEM_LDSO_PLUGIN };
    for (size_t i = 0; i < sizeof fixed_files / sizeof fixed_files[0]; ++i)
        if (!present_readonly(fixed_files[i]))
            return 1;
    if (missing) {
        if (!absent(SYSTEM_LDSO_DEP))
            return 1;
        puts(MARK "confirmed missing DT_NEEDED file " SYSTEM_LDSO_DEP);
    } else if (!present_readonly(SYSTEM_LDSO_DEP)) {
        return 1;
    }
    if (missing_interp) {
        if (!absent(SYSTEM_LDSO_INTERP))
            return 1;
        puts(MARK "confirmed missing PT_INTERP file " SYSTEM_LDSO_INTERP);
    } else if (!present_readonly(SYSTEM_LDSO_INTERP)) {
        return 1;
    }
    puts(MARK "installed payload files present and readonly");

    char *child_args[] = { SYSTEM_LDSO_PIE, SYSTEM_LDSO_ARG, NULL };
    char *clean_env[] = { NULL }; /* no LD_LIBRARY_PATH, LD_PRELOAD or shell override */
    pid_t pid;
    int rc = posix_spawn(&pid, child_args[0], NULL, NULL, child_args, clean_env);
    if (missing_interp) {
        if (rc == EIO) {
            puts(MARK "missing-interp spawn EIO; no child");
            return 0;
        }
        if (rc == 0)
            (void)waitpid(pid, NULL, 0);
        fprintf(stderr, MARK "FAIL expected interpreter spawn EIO; rc=%d\n", rc);
        return 1;
    }
    if (rc) {
        fprintf(stderr, MARK "FAIL spawn %s errno=%d\n", child_args[0], rc);
        return 1;
    }
    int status = -1;
    const int expected = missing ? 127 : 0;
    if (waitpid(pid, &status, 0) != pid || !WIFEXITED(status) || WEXITSTATUS(status) != expected) {
        fprintf(stderr, MARK "FAIL wait status=%d expected_exit=%d\n", status, expected);
        return 1;
    }
    puts(missing ? MARK "missing-needed child exit=127" : MARK "installed dynamic child exit=0");
    return 0;
}
