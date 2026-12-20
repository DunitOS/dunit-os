#define _GNU_SOURCE
#include <dunit/syscall.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <spawn.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

_Static_assert(SYS_EXECVE == 118, "the fixture requires the native execve v1 ABI");

static char name[] = "musl_execve_test";
static const char program[] = "/app/musl_execve_test";
static const char data_file[] = "/app/musl-execve-data";
static volatile int old_image;

#define CHECK(condition) do { \
	if (!(condition)) { \
		printf("[MUSL-EXECVE] FAIL line=%d errno=%d\n", __LINE__, errno); \
		return 1; \
	} \
} while (0)

static int number(const char *text)
{
	char *end;
	long n = strtol(text, &end, 10);
	return *text && !*end && n >= 0 && n <= INT_MAX ? (int)n : -1;
}

static int verify_image(int argc, char **argv, int inherit)
{
	CHECK(argc == 7 && !strcmp(argv[0], name) && !argv[6][0]);
	CHECK(getpid() == number(argv[2]) && old_image == 0);
	char cwd[32];
	CHECK(getcwd(cwd, sizeof cwd) && !strcmp(cwd, "/app"));
	const char *v = getenv("DUNIT_BRIDGE");
	CHECK(v && !strcmp(v, inherit ? "inherited" : "explicit"));
	CHECK((getenv("DUNIT_BRIDGE_OLD_ONLY") != NULL) == inherit);
	CHECK((getenv("DUNIT_BRIDGE_NEW_ONLY") != NULL) != inherit);
	int fd = number(argv[3]), alias = number(argv[4]), clo = number(argv[5]);
	CHECK(fd >= 0 && alias >= 0 && clo >= 0);
	CHECK(fcntl(clo, F_GETFD) == -1 && errno == EBADF);
	int flags = fcntl(fd, F_GETFL), alias_flags = fcntl(alias, F_GETFL);
	CHECK(flags >= 0 && alias_flags >= 0 && (flags & O_NONBLOCK) && (alias_flags & O_NONBLOCK));
	char byte;
	CHECK(read(fd, &byte, 1) == 1 && byte == 'e');
	CHECK(read(alias, &byte, 1) == 1 && byte == 'f');
	CHECK(close(fd) == 0 && close(alias) == 0);
	puts(inherit ? "[MUSL-EXECVE] execv inherited environ on the same PID"
		: "[MUSL-EXECVE] execve installed explicit argv and env on the same PID");
	return inherit ? 42 : 41;
}

static int execute_child(int inherit)
{
	CHECK(chdir("/app") == 0);
	CHECK(clearenv() == 0 && setenv("DUNIT_BRIDGE", "inherited", 1) == 0);
	CHECK(setenv("DUNIT_BRIDGE_OLD_ONLY", "yes", 1) == 0);
	int fd = open(data_file, O_RDONLY);
	CHECK(fd >= 0);
	int alias = dup(fd);
	int clo = fcntl(fd, F_DUPFD_CLOEXEC, 9);
	CHECK(alias >= 0 && clo >= 9);
	CHECK(fcntl(alias, F_SETFL, O_NONBLOCK) == 0);
	char bytes[2];
	CHECK(read(fd, bytes, 2) == 2 && !memcmp(bytes, "ab", 2));
	old_image = 78;

	char *just_name[] = { name, NULL };
	char *explicit_env[] = { "DUNIT_BRIDGE=explicit", "DUNIT_BRIDGE_NEW_ONLY=yes", NULL };
	if (!inherit) {
		char too_long_path[257], too_long_arg[130];
		memset(too_long_path, 'p', sizeof too_long_path - 1);
		too_long_path[sizeof too_long_path - 1] = 0;
		memset(too_long_arg, 'a', sizeof too_long_arg - 1);
		too_long_arg[sizeof too_long_arg - 1] = 0;
		char *oversize[] = { name, too_long_arg, NULL };
		CHECK(execve("", just_name, explicit_env) == -1 && errno == ENOENT);
		CHECK(execve("/app/musl-execve-absent", just_name, explicit_env) == -1 && errno == ENOENT);
		CHECK(execve(data_file, just_name, explicit_env) == -1 && errno == ENOEXEC);
		CHECK(execve(too_long_path, just_name, explicit_env) == -1 && errno == ENAMETOOLONG);
		CHECK(execve(program, oversize, explicit_env) == -1 && errno == E2BIG);
		CHECK(fcntl(clo, F_GETFD) == FD_CLOEXEC && old_image == 78);
		puts("[MUSL-EXECVE] failed libc calls preserve the old image and descriptors");
	}
	CHECK(read(alias, bytes, 2) == 2 && !memcmp(bytes, "cd", 2));
	char pid_s[24], fd_s[24], alias_s[24], clo_s[24];
	CHECK(snprintf(pid_s, sizeof pid_s, "%ld", (long)getpid()) > 0);
	CHECK(snprintf(fd_s, sizeof fd_s, "%d", fd) > 0);
	CHECK(snprintf(alias_s, sizeof alias_s, "%d", alias) > 0);
	CHECK(snprintf(clo_s, sizeof clo_s, "%d", clo) > 0);
	char *next[] = { name, inherit ? "verify-inherit" : "verify-explicit",
		pid_s, fd_s, alias_s, clo_s, "", NULL };
	if (inherit) execv("./musl_execve_test", next);
	else execve(program, next, explicit_env);
	printf("[MUSL-EXECVE] FAIL successful exec returned errno=%d\n", errno);
	return 1;
}

/* The call-scoped native wait set observes an exit without reaping it.
 * It sleeps until child finalization or a 20-second kernel deadline. The
 * public waitpid then consumes the same record once, without yield polling. */
static int observe_child(pid_t pid, int expected)
{
	enum { PROCESS = 4, EXITED = 32 };
	struct {
		uint32_t kind, interests;
		uint64_t object, token, deadline_ns;
	} interest = { PROCESS, EXITED, (uint64_t)pid, 1, 0 };
	struct {
		uint64_t token;
		uint32_t events, reserved;
		uint64_t data;
	} event = { 0 };
	_Static_assert(sizeof interest == 32 && sizeof event == 24, "native wait-set records");
	long n = syscall(SYS_WAIT_SET_WAIT, (long)(uintptr_t)&interest, 1L,
		(long)(uintptr_t)&event, 1L, 20000000000L, 0L);
	CHECK(n == 1 && event.token == interest.token && event.events == EXITED
		&& event.reserved == 0 && event.data == (uint64_t)expected);
	int status;
	CHECK(waitpid(pid, &status, WNOHANG) == pid && WIFEXITED(status)
		&& WEXITSTATUS(status) == expected);
	return 0;
}

static int supervise(int unsupported)
{
	/* A terminal launch is privileged. Only the spawned child execs. */
	long supported = syscall(SYS_ABI_QUERY, 2L, (long)SYS_EXECVE, 0L, 0L, 0L, 0L);
	CHECK(unsupported ? (supported == 0 || supported == 1) : supported == 1);
	char *modes[] = { "explicit", "inherit", "unavailable" };
	int codes[] = { 41, 42, 43 };
	for (int i = unsupported ? 2 : 0; i < (unsupported ? 3 : 2); i++) {
		char *argv[] = { name, modes[i], NULL };
		char *envp[] = { NULL };
		pid_t pid;
		CHECK(posix_spawn(&pid, program, NULL, NULL, argv, envp) == 0);
		CHECK(observe_child(pid, codes[i]) == 0);
	}
	puts(unsupported ? "[MUSL-EXECVE] parent reaped the unchanged ENOSYS caller"
		: "[MUSL-EXECVE] parent reaped both original PIDs and new exit statuses");
	return 0;
}

int main(int argc, char **argv)
{
	if (argc == 1) return supervise(0);
	if (!strcmp(argv[1], "check-unavailable")) return supervise(1);
	if (!strcmp(argv[1], "explicit")) return execute_child(0);
	if (!strcmp(argv[1], "inherit")) return execute_child(1);
	if (!strcmp(argv[1], "verify-explicit")) return verify_image(argc, argv, 0);
	if (!strcmp(argv[1], "verify-inherit")) return verify_image(argc, argv, 1);
	if (!strcmp(argv[1], "unavailable")) {
		char *next[] = { name, "unexpected", NULL };
		char *envp[] = { NULL };
		CHECK(execve(program, next, envp) == -1 && errno == ENOSYS);
		puts("[MUSL-EXECVE] valid call returned ENOSYS without replacing image");
		return 43;
	}
	puts("[MUSL-EXECVE] FAIL unexpected argument after exec");
	return 1;
}
