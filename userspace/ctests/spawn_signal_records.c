/* Local, ordinary-child-only SpawnArgs record qualification. */
#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include <errno.h>
#include <pthread.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>
#include <sys/wait.h>

#define CHECK(c) do { if (!(c)) { printf("[SPAWN-SIGNAL] FAIL line=%d errno=%d\n", __LINE__, errno); return 1; } } while (0)
#define BIT(s) (UINT64_C(1) << ((s)-1))
/* Keep the wire independent of libc's posix_spawn serializer. */
#define PATH "/app/spawn-signals-native"
struct record { uint32_t tag, low, high, flags, mode, size; };
_Static_assert(sizeof(struct record) == 24, "SpawnArgs record size");
static struct record sigrec(unsigned tag, uint64_t bits) {
    return (struct record){tag, (uint32_t)bits, (uint32_t)(bits >> 32), 0, 0, 0};
}
static long spawn_records(const char *mode, const struct record *records, size_t count, int extended) {
    unsigned char block[4096] = {0};
    static const char name[] = "spawn-signals-native";
    size_t off = 0;
    memcpy(block, name, sizeof name); off += sizeof name;
    size_t mode_size = strlen(mode) + 1;
    memcpy(block + off, mode, mode_size); off += mode_size;
    size_t len = off + count * sizeof(*records);
    if (len > sizeof block) { errno = E2BIG; return -1; }
    if (count) memcpy(block + off, records, count * sizeof(*records));
    return syscall(79, PATH, strlen(PATH), block,
                   (unsigned long)len | (extended ? (1UL << 63) : 0UL),
                   2UL, extended ? off : 0x1234UL);
}
static int launch(const char *mode, const struct record *records, size_t count, int extended) {
    long pid = spawn_records(mode, records, count, extended);
    CHECK(pid > 0);
    int status;
    CHECK(waitpid((pid_t)pid, &status, 0) == pid);
    CHECK(WIFEXITED(status) && WEXITSTATUS(status) == 0);
    return 0;
}
static void caught(int signal_number) { (void)signal_number; }
static int disposition(int signo, void (*handler)(int)) {
    struct sigaction action;
    return sigaction(signo, NULL, &action) == 0 && action.sa_handler == handler;
}

static int child(const char *mode) {
    sigset_t mask, pending;
    stack_t stack;
    CHECK(sigprocmask(SIG_SETMASK, NULL, &mask) == 0);
    CHECK(sigpending(&pending) == 0);
    CHECK(sigaltstack(NULL, &stack) == 0 && (stack.ss_flags & SS_DISABLE));
    CHECK(sigismember(&pending, SIGUSR2) == 0);
    CHECK(disposition(SIGUSR2, SIG_DFL));
    CHECK(sigismember(&mask, SIGKILL) == 0 && sigismember(&mask, SIGSTOP) == 0);
    if (!strcmp(mode, "legacy")) {
        CHECK(disposition(SIGUSR1, SIG_DFL));
        CHECK(disposition(SIGPIPE, SIG_DFL));
        CHECK(disposition(40, SIG_DFL));
        CHECK(sigismember(&mask, SIGUSR2) == 0 && sigismember(&mask, 40) == 0);
        puts("[SPAWN-SIGNAL] child legacy PASS");
    } else if (!strcmp(mode, "inherit")) {
        CHECK(disposition(SIGUSR1, SIG_IGN));
        CHECK(disposition(SIGPIPE, SIG_DFL));
        CHECK(disposition(40, SIG_DFL));
        CHECK(sigismember(&mask, SIGUSR2) == 1 && sigismember(&mask, 40) == 0);
        puts("[SPAWN-SIGNAL] child inherit PASS");
    } else if (!strcmp(mode, "explicit")) {
        CHECK(disposition(SIGUSR1, SIG_IGN));
        CHECK(disposition(SIGPIPE, SIG_IGN));
        CHECK(disposition(40, SIG_IGN));
        CHECK(sigismember(&mask, SIGUSR2) == 0 && sigismember(&mask, 40) == 1);
        puts("[SPAWN-SIGNAL] child explicit PASS");
    } else if (!strcmp(mode, "worker")) {
        CHECK(disposition(SIGUSR1, SIG_IGN));
        CHECK(disposition(SIGPIPE, SIG_IGN));
        CHECK(disposition(40, SIG_IGN));
        CHECK(sigismember(&mask, SIGUSR2) == 0 && sigismember(&mask, 40) == 1);
        puts("[SPAWN-SIGNAL] child worker PASS");
    } else {
        return 2;
    }
    return 0;
}
static int reject(const struct record *records, size_t count) {
    errno = 0;
    CHECK(spawn_records("legacy", records, count, 1) == -1 && errno == EINVAL);
    int status;
    errno = 0;
    CHECK(waitpid(-1, &status, WNOHANG) == -1 && errno == ECHILD);
    return 0;
}
static void *worker(void *unused) {
    (void)unused;
    sigset_t mask;
    sigemptyset(&mask); sigaddset(&mask, 40);
    if (pthread_sigmask(SIG_SETMASK, &mask, NULL)) return (void *)(uintptr_t)1;
    struct record r = sigrec(7, 0);
    return (void *)(uintptr_t)launch("worker", &r, 1, 1);
}
int main(int argc, char **argv) {
    if (argc == 2) return child(argv[1]);
    struct sigaction sa = {0};
    sigemptyset(&sa.sa_mask);
    sa.sa_handler = SIG_IGN;
    CHECK(sigaction(SIGUSR1, &sa, NULL) == 0);
    CHECK(sigaction(SIGPIPE, &sa, NULL) == 0);
    CHECK(sigaction(40, &sa, NULL) == 0);
    sa.sa_handler = caught;
    CHECK(sigaction(SIGUSR2, &sa, NULL) == 0);
    sigset_t mask, pending;
    sigemptyset(&mask); sigaddset(&mask, SIGUSR2);
    CHECK(sigprocmask(SIG_SETMASK, &mask, NULL) == 0);
    CHECK(raise(SIGUSR2) == 0 && sigpending(&pending) == 0 && sigismember(&pending, SIGUSR2) == 1);
    static unsigned char altmem[16384];
    stack_t alt = {.ss_sp = altmem, .ss_size = sizeof altmem};
    CHECK(sigaltstack(&alt, NULL) == 0);
    /* Legacy launch ignores its sixth register, including the arbitrary value. */
    CHECK(launch("legacy", NULL, 0, 0) == 0);
    CHECK(launch("legacy", NULL, 0, 1) == 0);
    struct record inherit = sigrec(7, BIT(SIGPIPE) | BIT(40));
    CHECK(launch("inherit", &inherit, 1, 1) == 0);
    struct record explicit_mask[] = {
        sigrec(8, BIT(40) | BIT(SIGKILL) | BIT(SIGSTOP)),
        sigrec(7, 0)
    };
    CHECK(launch("explicit", explicit_mask, 2, 1) == 0);
    pthread_t tid;
    void *result;
    CHECK(pthread_create(&tid, NULL, worker, NULL) == 0);
    CHECK(pthread_join(tid, &result) == 0 && result == NULL);
    /* Every listed malformed record is rejected before creating a child. */
    struct record duplicate_default[] = {sigrec(7, 0), sigrec(7, 0)};
    CHECK(reject(duplicate_default, 2) == 0);
    struct record orphan = sigrec(8, 0);
    CHECK(reject(&orphan, 1) == 0);
    struct record duplicate_mask[] = {sigrec(7, 0), sigrec(8, 0), sigrec(8, 0)};
    CHECK(reject(duplicate_mask, 3) == 0);
    struct record invalid = sigrec(7, 0); invalid.flags = 1;
    CHECK(reject(&invalid, 1) == 0);
    invalid = sigrec(7, 0); invalid.mode = 1;
    CHECK(reject(&invalid, 1) == 0);
    invalid = sigrec(7, 0); invalid.size = 1;
    CHECK(reject(&invalid, 1) == 0);
    invalid = sigrec(8, 0); invalid.flags = 1;
    struct record invalid_mask[] = {sigrec(7, 0), invalid};
    CHECK(reject(invalid_mask, 2) == 0);
    struct record too_many[65] = {sigrec(7, 0), sigrec(8, 0)};
    for (unsigned i = 2; i < 65; ++i) too_many[i] = (struct record){.tag=1,.low=10};
    CHECK(reject(too_many, 65) == 0);
    puts("[SPAWN-SIGNAL] malformed records refusal PASS");
    CHECK(disposition(SIGUSR1, SIG_IGN) && disposition(SIGPIPE, SIG_IGN));
    CHECK(disposition(SIGUSR2, caught) && disposition(40, SIG_IGN));
    CHECK(sigprocmask(SIG_SETMASK, NULL, &mask) == 0 && sigismember(&mask, SIGUSR2) == 1);
    CHECK(sigismember(&mask, 40) == 0);
    CHECK(sigpending(&pending) == 0 && sigismember(&pending, SIGUSR2) == 1);
    CHECK(sigaltstack(NULL, &alt) == 0 && alt.ss_sp == altmem && !(alt.ss_flags & SS_DISABLE));
    puts("[SPAWN-SIGNAL] parent unchanged PASS");
    return 0;
}
