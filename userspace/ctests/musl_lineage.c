#define _GNU_SOURCE
#include <dunit/abi_query.h>
#include <unistd.h>
#include <errno.h>
#include <pthread.h>
#include <spawn.h>
#include <sys/wait.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

extern char **environ;
static const char self[] = "/app/musl_lineage";
static const char peer[] = "/app/musl_lineage_peer";
static long identity(void) {
    return syscall(SYS_ABI_QUERY, DUNIT_ABI_QUERY_PROCESS_LINEAGE, DUNIT_PROCESS_LINEAGE_VERSION_V1);
}
static long ordinary(void) {
    return syscall(SYS_ABI_QUERY, DUNIT_ABI_QUERY_PROCESS_LAUNCH, DUNIT_PROCESS_LAUNCH_VERSION_V1);
}
static void *worker(void *opaque) {
    long *result = opaque;
    *result = identity();
    return NULL;
}
static int wait_success(pid_t pid) {
    int status;
    return pid > 0 && waitpid(pid, &status, 0) == pid && WIFEXITED(status) && WEXITSTATUS(status) == 0;
}
static int fail(const char *phase) {
    printf("[LINEAGE-FAIL] %s errno=%d\n", phase, errno);
    return 1;
}
int main(int argc, char **argv) {
    long id = identity();
    if (id <= 0) return fail("principal");
    errno = 0;
    if (syscall(SYS_ABI_QUERY, DUNIT_ABI_QUERY_PROCESS_LINEAGE, 0) != -1 || errno != EINVAL)
        return fail("invalid version");
    if (argc == 1) {
        char expected[32];
        snprintf(expected, sizeof expected, "%ld", id);
        printf("[LINEAGE-ROOT] id=%ld ordinary=%ld\n", id, ordinary());
        char *child[] = {"musl_lineage", "child", expected, NULL};
        pid_t pid;
        if (posix_spawn(&pid, self, NULL, NULL, child, environ) != 0 || !wait_success(pid))
            return fail("spawn child");
        printf("[LINEAGE-PASS] id=%ld\n", id);
        return 0;
    }
    if (argc != 3 || id != strtol(argv[2], NULL, 10) ||
        ordinary() != DUNIT_PROCESS_LAUNCH_ORDINARY) return fail("ordinary inherited");
    if (!strcmp(argv[1], "after-exec")) {
        printf("[LINEAGE-EXEC] id=%ld\n", id);
        return 0;
    }
    if (strcmp(argv[1], "child")) return fail("phase");
    printf("[LINEAGE-CHILD] id=%ld ordinary=1\n", id);
    long thread_id = 0;
    pthread_t thread;
    if (pthread_create(&thread, NULL, worker, &thread_id) ||
        pthread_join(thread, NULL) || thread_id != id) return fail("thread inheritance");
    printf("[LINEAGE-THREAD] id=%ld\n", thread_id);
    if (fflush(stdout) != 0) return fail("thread receipt flush");
    // Native SpawnProcess path as a child of an already ordinary process.
    long pid = syscall(SYS_SPAWN_PROCESS, peer, strlen(peer));
    if (pid <= 0 || !wait_success((pid_t)pid)) return fail("native spawn peer");
    char *next[] = {"musl_lineage", "after-exec", argv[2], NULL};
    execve(self, next, environ);
    return fail("exec");
}
