/* Harmless native regression witness. Only fixed disposable dummy bytes are
 * ever written. No runtime library, loader, role code, or real user's file. */
#include <dunit/abi_query.h>
#include <dunit/posix-sockets.h>
#include <errno.h>
#include <fcntl.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/wait.h>
#include <unistd.h>

#define APP "/app/wing_mutability_probe"
#define LIB_DUMMY "/system/lib/wing-mutability-fixture.bin"
#define SEALED_DUMMY "/system/libexec/wing-mutability-fixture.bin"
#define BEFORE "dummy-original\n"
#define AFTER "Dummy-original\n"
#define CHECK(x) do { if (!(x)) { fprintf(stderr, "WING_MUTABILITY_FAIL line=%d errno=%d\n", __LINE__, errno); return 1; } } while (0)

static long launch_state(void)
{
    return syscall(SYS_ABI_QUERY, (long)DUNIT_ABI_QUERY_PROCESS_LAUNCH,
                   (long)DUNIT_PROCESS_LAUNCH_VERSION_V1, 0L, 0L, 0L, 0L);
}
static int expect_bytes(const char *path, const char *expected)
{
    char buf[64];
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    if (fd < 0) return 0;
    ssize_t n = read(fd, buf, sizeof buf);
    int closed = close(fd);
    return closed == 0 && n == (ssize_t)strlen(expected) && !memcmp(buf, expected, (size_t)n);
}
static int expect_denied(const char *path)
{
    errno = 0;
    int fd = open(path, O_RDWR | O_CLOEXEC);
    if (fd >= 0) { (void)close(fd); return 0; }
    return errno == EACCES;
}
static void mark(const char *str)
{
    puts(str); fflush(stdout);
}
static int child(int live)
{
    CHECK(launch_state() == DUNIT_PROCESS_LAUNCH_ORDINARY);
    CHECK(!getenv("DUNIT_NET_ROOT"));
    errno = 0;
    CHECK(socket(AF_INET, SOCK_STREAM | SOCK_CLOEXEC, 0) == -1 && errno == EACCES);
    mark("WING_MUTABILITY ordinary child TCP denied");
    CHECK(expect_bytes(LIB_DUMMY, BEFORE));
    if (live) {
        CHECK(expect_bytes(SEALED_DUMMY, BEFORE));
        CHECK(expect_denied(SEALED_DUMMY));
        CHECK(expect_bytes(SEALED_DUMMY, BEFORE));
        mark("WING_MUTABILITY live sealed libexec dummy unchanged EACCES");
        int fd = open(LIB_DUMMY, O_RDWR | O_CLOEXEC);
        CHECK(fd >= 0);
        CHECK(write(fd, AFTER, 1) == 1);
        CHECK(close(fd) == 0);
        CHECK(expect_bytes(LIB_DUMMY, AFTER));
        mark("WING_MUTABILITY live system lib dummy changed by ordinary child");
    } else {
        CHECK(expect_denied(LIB_DUMMY));
        CHECK(expect_bytes(LIB_DUMMY, BEFORE));
        mark("WING_MUTABILITY installed system lib dummy unchanged EACCES");
    }
    return 0;
}
int main(int argc, char **argv)
{
    CHECK(argc == 2);
    if (!strcmp(argv[1], "child-live")) return child(1);
    if (!strcmp(argv[1], "child-installed")) return child(0);
    const int live = !strcmp(argv[1], "live");
    CHECK(live || !strcmp(argv[1], "installed"));
    /* The terminal itself is privileged in Default mode, so do not make
     * the mutation here. SpawnArgs must create a genuinely ordinary child. */
    CHECK(launch_state() == (live ? DUNIT_PROCESS_LAUNCH_DENIED : DUNIT_PROCESS_LAUNCH_ORDINARY));
    char *args[] = {APP, live ? "child-live" : "child-installed", NULL};
    char *empty[] = {NULL};
    pid_t pid;
    CHECK(posix_spawn(&pid, APP, NULL, NULL, args, empty) == 0 && pid > 0);
    int status;
    CHECK(waitpid(pid, &status, 0) == pid && WIFEXITED(status) && WEXITSTATUS(status) == 0);
    mark("WING_MUTABILITY parent reaped ordinary child Exit0");
    return 0;
}
