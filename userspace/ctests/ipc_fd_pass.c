#define _GNU_SOURCE
#include <dunit/syscall.h>
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <spawn.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

extern char **environ;

#define CHECK(cond) do { \
	if (!(cond)) { \
		fprintf(stderr, "FAIL %s:%d: %s (errno=%d)\n", __FILE__, __LINE__, #cond, errno); \
		return 1; \
	} \
} while (0)

static long raw_syscall6(long n, long a1, long a2, long a3, long a4, long a5, long a6)
{
	long ret;
	register long r10 __asm__("r10") = a4;
	register long r8 __asm__("r8") = a5;
	register long r9 __asm__("r9") = a6;
	__asm__ __volatile__("syscall"
		: "=a"(ret)
		: "a"(n), "D"(a1), "S"(a2), "d"(a3), "r"(r10), "r"(r8), "r"(r9)
		: "rcx", "r11", "memory");
	return ret;
}

static long ipc_send_fd(uint32_t target, const uint32_t *fds, size_t n, const void *msg, size_t len, uint64_t flags)
{
	return raw_syscall6(SYS_IPC_SEND_FD, (long)target, (long)(uintptr_t)fds, (long)n,
		(long)(uintptr_t)msg, (long)len, (long)flags);
}

static long ipc_recv_fd(void *msg, size_t cap, uint32_t *sender, uint32_t *fds_out, uint32_t *fd_count_inout, uint64_t flags)
{
	return raw_syscall6(SYS_IPC_RECEIVE_FD, (long)(uintptr_t)msg, (long)cap,
		(long)(uintptr_t)sender, (long)(uintptr_t)fds_out,
		(long)(uintptr_t)fd_count_inout, (long)flags);
}

static int child_main(void)
{
	/* Wait via WaitEvent or poll IPC for parent's attached FDs. */
	uint8_t buf[64];
	uint32_t sender = 0;
	uint32_t fds[8];
	uint32_t fd_count = 8;

	for (;;) {
		fd_count = 8;
		long r = ipc_recv_fd(buf, sizeof buf, &sender, fds, &fd_count, 1 /* IPC_FD_CLOEXEC */);
		if (r == -EAGAIN) {
			raw_syscall6(SYS_WAIT_EVENT, 5000, 0, 0, 0, 0, 0);
			continue;
		}
		CHECK(r == 5 && memcmp(buf, "hello", 5) == 0);
		break;
	}
	CHECK(sender > 0);
	CHECK(fd_count == 2);

	int vfs_fd = (int)fds[0];
	int pipe_wr = (int)fds[1];

	/* Verify FD_CLOEXEC was applied on receive due to flags=1. */
	CHECK((fcntl(vfs_fd, F_GETFD) & FD_CLOEXEC) != 0);
	CHECK((fcntl(pipe_wr, F_GETFD) & FD_CLOEXEC) != 0);

	/* Parent wrote "ABC" before sending; shared open-file offset reads from offset 3. */
	char tail[16] = { 0 };
	CHECK(read(vfs_fd, tail, 3) == 3 && memcmp(tail, "DEF", 3) == 0);

	/* Append via transferred fd so parent observes write on same description. */
	CHECK(write(vfs_fd, "XYZ", 3) == 3);
	CHECK(close(vfs_fd) == 0);

	/* Write to transferred pipe write-end, then close so parent sees EOF after "OK!". */
	CHECK(write(pipe_wr, "OK!", 3) == 3);
	CHECK(close(pipe_wr) == 0);
	return 0;
}

int main(int argc, char **argv)
{
	if (argc >= 2 && strcmp(argv[1], "child") == 0)
		return child_main();

	/* 1. Prepare a VFS file with "ABCDEF" and rewind offset to 3 ("ABC" already consumed). */
	int vfd = open("/tmp/fdpass_test.txt", O_CREAT | O_RDWR | O_TRUNC, 0644);
	CHECK(vfd >= 0);
	CHECK(write(vfd, "ABCDEF", 6) == 6);
	CHECK(lseek(vfd, 3, SEEK_SET) == 3);

	/* 2. Pipe whose write end will be closed in parent after sending to child. */
	int pfd[2];
	CHECK(pipe(pfd) == 0);

	/* 3. Negative checks: invalid fd -> EBADF, dead/nonexistent pid -> ENOENT, invalid flags -> EINVAL. */
	uint32_t bad_fd = 999;
	CHECK(ipc_send_fd((uint32_t)getpid(), &bad_fd, 1, "x", 1, 0) == -EBADF);
	CHECK(ipc_send_fd(999999U, (uint32_t *)&vfd, 1, "x", 1, 0) == -ENOENT);
	CHECK(ipc_send_fd((uint32_t)getpid(), (uint32_t *)&vfd, 1, "x", 1, 99) == -EINVAL);

	/* Legacy ReceiveMessage must refuse to drop a message with FD attachments (EOPNOTSUPP). */
	uint32_t self_fds[2] = { (uint32_t)vfd, (uint32_t)pfd[1] };
	CHECK(ipc_send_fd((uint32_t)getpid(), self_fds, 2, "self", 4, 0) == 4);
	uint8_t tmp[16];
	CHECK(raw_syscall6(SYS_RECEIVE_MESSAGE, (long)(uintptr_t)tmp, sizeof tmp, 0, 0, 0, 0) == -EOPNOTSUPP);
	uint32_t sender = 0, out_fds[4], cnt = 4;

	/* Leave one slot for a two-fd packet and force rollback after the first install. */
	int held[1024];
	size_t held_count = 0;
	while (held_count < sizeof held / sizeof held[0]) {
		int fd = dup(vfd);
		if (fd < 0)
			break;
		held[held_count++] = fd;
	}
	CHECK(held_count >= 2 && errno == ENFILE);
	const int free_slot = held[--held_count];
	CHECK(close(free_slot) == 0);
	memset(tmp, 0xaa, sizeof tmp);
	out_fds[0] = UINT32_MAX;
	CHECK(ipc_recv_fd(tmp, sizeof tmp, &sender, out_fds, &cnt, 0) == -ENFILE);
	CHECK(tmp[0] == 0xaa && sender == 0 && cnt == 4 && out_fds[0] == UINT32_MAX);
	CHECK(dup(vfd) == free_slot);
	CHECK(close(free_slot) == 0);
	CHECK(close(held[--held_count]) == 0);
	CHECK(ipc_recv_fd(tmp, sizeof tmp, &sender, out_fds, &cnt, 0) == 4);
	CHECK(cnt == 2 && sender == (uint32_t)getpid() && memcmp(tmp, "self", 4) == 0);
	CHECK(close((int)out_fds[0]) == 0 && close((int)out_fds[1]) == 0);
	while (held_count > 0)
		CHECK(close(held[--held_count]) == 0);
	printf("[IPC-FD] descriptor exhaustion rollback and retry PASS\n");

	/* 4. Spawn child with clean isolated fd table (close parent's test fds across spawn). */
	posix_spawn_file_actions_t fa;
	CHECK(posix_spawn_file_actions_init(&fa) == 0);
	CHECK(posix_spawn_file_actions_addclose(&fa, vfd) == 0);
	CHECK(posix_spawn_file_actions_addclose(&fa, pfd[0]) == 0);
	CHECK(posix_spawn_file_actions_addclose(&fa, pfd[1]) == 0);

	pid_t child = 0;
	char *cargv[] = { "ipc_fd_pass", "child", NULL };
	CHECK(posix_spawn(&child, "/app/ipc_fd_pass", &fa, NULL, cargv, environ) == 0);
	posix_spawn_file_actions_destroy(&fa);

	/* Send vfd and pfd[1] to child over Dunit IPC, then close pfd[1] locally! */
	uint32_t pass_fds[2] = { (uint32_t)vfd, (uint32_t)pfd[1] };
	CHECK(ipc_send_fd((uint32_t)child, pass_fds, 2, "hello", 5, 0) == 5);
	CHECK(close(pfd[1]) == 0);

	/* Parent reads from pipe read-end until child writes "OK!" and closes its transferred write-end (EOF). */
	char pipe_buf[16] = { 0 };
	size_t total = 0;
	for (;;) {
		ssize_t n = read(pfd[0], pipe_buf + total, sizeof pipe_buf - total);
		CHECK(n >= 0);
		if (n == 0)
			break;
		total += (size_t)n;
	}
	CHECK(total == 3 && memcmp(pipe_buf, "OK!", 3) == 0);
	CHECK(close(pfd[0]) == 0);

	int st = 0;
	CHECK(waitpid(child, &st, 0) == child);
	CHECK(WIFEXITED(st) && WEXITSTATUS(st) == 0);

	/* Verify child wrote "XYZ" after reading "DEF" via transferred VFS description! */
	CHECK(lseek(vfd, 0, SEEK_SET) == 0);
	char full[16] = { 0 };
	CHECK(read(vfd, full, 9) == 9 && memcmp(full, "ABCDEFXYZ", 9) == 0);
	const uint32_t unread_fd = (uint32_t)vfd;
	CHECK(ipc_send_fd((uint32_t)getpid(), &unread_fd, 1, "unread", 6, 0) == 6);
	CHECK(close(vfd) == 0);
	CHECK(unlink("/tmp/fdpass_test.txt") == 0);
	/* The unopened packet now holds the final VFS reference. Exec checks that
	   exit released it before reporting completion to the shell. */

	printf("[IPC-FD] Multi-process FD passing over IPC PASS\n");
	return 0;
}
