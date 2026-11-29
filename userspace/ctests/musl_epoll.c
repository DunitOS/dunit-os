#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <pthread.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/epoll.h>
#include <time.h>
#include <unistd.h>

#define CHECK(cond) do { \
	if (!(cond)) { \
		fprintf(stderr, "FAIL %s:%d: %s (errno=%d)\n", __FILE__, __LINE__, #cond, errno); \
		return 1; \
	} \
} while (0)

static volatile sig_atomic_t pwait_sig = 0;
static void usr1_handler(int sig) { pwait_sig = sig; }

struct writer_arg {
	int fd;
	int ms;
	char ch;
};

static void *delayed_write(void *p)
{
	struct writer_arg *w = p;
	struct timespec ts = { 0, (long)w->ms * 1000000L };
	nanosleep(&ts, NULL);
	(void)write(w->fd, &w->ch, 1);
	return NULL;
}

static void *delayed_kill(void *p)
{
	pthread_t tgt = (pthread_t)(uintptr_t)p;
	struct timespec ts = { 0, 20000000L };
	nanosleep(&ts, NULL);
	pthread_kill(tgt, SIGUSR1);
	return NULL;
}

int main(void)
{
	/* 1. epoll_create1 validation + EPOLL_CLOEXEC */
	CHECK(epoll_create1(0x1234) == -1 && errno == EINVAL);
	CHECK(epoll_create(0) == -1 && errno == EINVAL);

	int ep = epoll_create1(EPOLL_CLOEXEC);
	CHECK(ep >= 0);
	CHECK((fcntl(ep, F_GETFD) & FD_CLOEXEC) != 0);

	int pfd[2];
	CHECK(pipe(pfd) == 0);

	/* 2. epoll_ctl validation + level-triggered repeat readiness */
	struct epoll_event ev;
	ev.events = EPOLLIN;
	ev.data.u64 = 0xCAFE0001ULL;
	CHECK(epoll_ctl(ep, EPOLL_CTL_ADD, pfd[0], &ev) == 0);
	CHECK(epoll_ctl(ep, EPOLL_CTL_ADD, pfd[0], &ev) == -1 && errno == EEXIST);
	CHECK(epoll_ctl(ep, EPOLL_CTL_DEL, 999, NULL) == -1 && errno == ENOENT);

	struct epoll_event out[4];
	CHECK(epoll_wait(ep, out, 4, 0) == 0);

	CHECK(write(pfd[1], "AB", 2) == 2);
	CHECK(epoll_wait(ep, out, 4, 0) == 1);
	CHECK((out[0].events & EPOLLIN) != 0 && out[0].data.u64 == 0xCAFE0001ULL);
	CHECK(epoll_wait(ep, out, 4, 0) == 1);

	char buf[8];
	CHECK(read(pfd[0], buf, 2) == 2);
	CHECK(epoll_wait(ep, out, 4, 0) == 0);

	/* 3. Edge-triggered (EPOLLET): partial read must NOT re-trigger until new write */
	ev.events = EPOLLIN | EPOLLET;
	ev.data.u64 = 0xED6E0002ULL;
	CHECK(epoll_ctl(ep, EPOLL_CTL_MOD, pfd[0], &ev) == 0);
	CHECK(write(pfd[1], "XYZW", 4) == 4);
	CHECK(epoll_wait(ep, out, 4, 0) == 1 && out[0].data.u64 == 0xED6E0002ULL);
	CHECK(read(pfd[0], buf, 1) == 1 && buf[0] == 'X');
	CHECK(epoll_wait(ep, out, 4, 0) == 0);
	CHECK(write(pfd[1], "Q", 1) == 1);
	CHECK(epoll_wait(ep, out, 4, 0) == 1);
	CHECK(read(pfd[0], buf, 4) == 4 && memcmp(buf, "YZWQ", 4) == 0);
	CHECK(epoll_wait(ep, out, 4, 0) == 0);

	/* 4. EPOLLONESHOT disarms after one delivery until MOD re-arms */
	ev.events = EPOLLIN | EPOLLONESHOT;
	ev.data.u64 = 0x1111ULL;
	CHECK(epoll_ctl(ep, EPOLL_CTL_MOD, pfd[0], &ev) == 0);
	CHECK(write(pfd[1], "1", 1) == 1);
	CHECK(epoll_wait(ep, out, 4, 0) == 1 && out[0].data.u64 == 0x1111ULL);
	CHECK(epoll_wait(ep, out, 4, 0) == 0);
	ev.data.u64 = 0x2222ULL;
	CHECK(epoll_ctl(ep, EPOLL_CTL_MOD, pfd[0], &ev) == 0);
	CHECK(epoll_wait(ep, out, 4, 0) == 1 && out[0].data.u64 == 0x2222ULL);
	CHECK(read(pfd[0], buf, 1) == 1 && buf[0] == '1');
	CHECK(epoll_ctl(ep, EPOLL_CTL_DEL, pfd[0], NULL) == 0);

	/* 5. Blocking epoll_wait woken by worker thread write */
	ev.events = EPOLLIN;
	ev.data.u64 = 0xBEEFULL;
	CHECK(epoll_ctl(ep, EPOLL_CTL_ADD, pfd[0], &ev) == 0);
	pthread_t thr;
	struct writer_arg w = { pfd[1], 20, 'K' };
	CHECK(pthread_create(&thr, NULL, delayed_write, &w) == 0);
	CHECK(epoll_wait(ep, out, 4, 2000) == 1 && out[0].data.u64 == 0xBEEFULL);
	CHECK(read(pfd[0], buf, 1) == 1 && buf[0] == 'K');
	pthread_join(thr, NULL);
	CHECK(epoll_ctl(ep, EPOLL_CTL_DEL, pfd[0], NULL) == 0);
	close(pfd[0]);
	close(pfd[1]);

	/* 6. epoll_pwait atomic sigmask swap + EINTR */
	struct sigaction sa;
	memset(&sa, 0, sizeof sa);
	sa.sa_handler = usr1_handler;
	CHECK(sigaction(SIGUSR1, &sa, NULL) == 0);
	sigset_t blk, empty, cur;
	sigemptyset(&blk);
	sigaddset(&blk, SIGUSR1);
	sigemptyset(&empty);
	CHECK(sigprocmask(SIG_BLOCK, &blk, NULL) == 0);
	pwait_sig = 0;
	CHECK(pthread_create(&thr, NULL, delayed_kill, (void *)(uintptr_t)pthread_self()) == 0);
	CHECK(epoll_pwait(ep, out, 4, 2000, &empty) == -1 && errno == EINTR);
	CHECK(pwait_sig == SIGUSR1);
	pthread_join(thr, NULL);
	CHECK(sigprocmask(SIG_SETMASK, NULL, &cur) == 0 && sigismember(&cur, SIGUSR1) == 1);
	CHECK(sigprocmask(SIG_UNBLOCK, &blk, NULL) == 0);

	/* 7. High-density O(ready) scaling: 120 idle pipes + 1 active pipe */
	int pipes[120][2];
	for (int i = 0; i < 120; i++) {
		CHECK(pipe(pipes[i]) == 0);
		struct epoll_event e;
		e.events = EPOLLIN;
		e.data.u64 = (uint64_t)(1000 + i);
		CHECK(epoll_ctl(ep, EPOLL_CTL_ADD, pipes[i][0], &e) == 0);
	}
	CHECK(write(pipes[97][1], "R", 1) == 1);
	for (int iter = 0; iter < 500; iter++) {
		int n = epoll_wait(ep, out, 4, 0);
		CHECK(n == 1 && out[0].data.u64 == 1097);
	}
	CHECK(read(pipes[97][0], buf, 1) == 1 && buf[0] == 'R');
	CHECK(epoll_wait(ep, out, 4, 0) == 0);
	for (int i = 0; i < 120; i++) {
		close(pipes[i][0]);
		close(pipes[i][1]);
	}
	close(ep);

	printf("[EPOLL] Persistent WaitSet & epoll parity PASS\n");
	return 0;
}
