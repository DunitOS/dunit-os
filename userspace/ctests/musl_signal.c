#define _GNU_SOURCE
#include <errno.h>
#include <poll.h>
#include <pthread.h>
#include <setjmp.h>
#include <signal.h>
#include <spawn.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

extern char **environ;

#define CHECK(cond) do { \
	if (!(cond)) { \
		fprintf(stderr, "FAIL %s:%d: %s (errno=%d)\n", __FILE__, __LINE__, #cond, errno); \
		return 1; \
	} \
} while (0)

static volatile sig_atomic_t got_sig = 0;
static volatile sig_atomic_t got_code = 0;
static volatile uintptr_t got_addr = 0;
static volatile uintptr_t handler_sp = 0;
static volatile int onstack_inside = 0;
static volatile pthread_t handler_thread = 0;
static volatile int nested_seen = 0;
static sigjmp_buf fault_jmp;

static void basic_info_handler(int sig, siginfo_t *si, void *uctx)
{
	ucontext_t *uc = (ucontext_t *)uctx;
	(void)uc;
	got_sig = sig;
	got_code = si ? si->si_code : -999;
	got_addr = si ? (uintptr_t)si->si_addr : 0;
	handler_thread = pthread_self();

	int local_var = 0;
	handler_sp = (uintptr_t)&local_var;

	stack_t cur;
	if (sigaltstack(NULL, &cur) == 0 && (cur.ss_flags & SS_ONSTACK))
		onstack_inside = 1;
}

static void fault_jmp_handler(int sig, siginfo_t *si, void *uctx)
{
	(void)uctx;
	got_sig = sig;
	got_code = si ? si->si_code : -999;
	got_addr = si ? (uintptr_t)si->si_addr : 0;
	siglongjmp(fault_jmp, sig);
}

static void nodefer_handler(int sig)
{
	if (sig == SIGUSR2 && nested_seen == 0) {
		nested_seen = 1;
		raise(SIGUSR2);
		nested_seen = 2;
	}
	got_sig += 1;
}

struct sender_arg {
	pthread_t target;
	int sig;
	int pipe_write_fd;
	int ms_delay;
};

static void *delayed_signal_sender(void *p)
{
	struct sender_arg *a = p;
	struct timespec ts = { 0, (long)a->ms_delay * 1000000L };
	nanosleep(&ts, NULL);
	pthread_kill(a->target, a->sig);
	if (a->pipe_write_fd >= 0) {
		struct timespec ts2 = { 0, 20000000L };
		nanosleep(&ts2, NULL);
		char b = 'Z';
		(void)write(a->pipe_write_fd, &b, 1);
	}
	return NULL;
}

static void *thread_target_fn(void *p)
{
	(void)p;
	sigset_t mask;
	sigemptyset(&mask);
	sigsuspend(&mask);
	return (void *)(uintptr_t)(got_sig == SIGUSR1 && pthread_equal(handler_thread, pthread_self()));
}

static int test_basic_mask_suspend_altstack(void)
{
	/* 1. sigaction(SA_SIGINFO) + raise + sigreturn */
	struct sigaction sa;
	memset(&sa, 0, sizeof sa);
	sa.sa_sigaction = basic_info_handler;
	sa.sa_flags = SA_SIGINFO;
	sigemptyset(&sa.sa_mask);
	CHECK(sigaction(SIGUSR1, &sa, NULL) == 0);

	got_sig = 0;
	CHECK(raise(SIGUSR1) == 0);
	CHECK(got_sig == SIGUSR1);
	CHECK(got_code == SI_TKILL);

	/* 2. sigprocmask block -> sigpending -> unblock delivers synchronously */
	sigset_t blk, old, pend;
	sigemptyset(&blk);
	sigaddset(&blk, SIGUSR1);
	CHECK(sigprocmask(SIG_BLOCK, &blk, &old) == 0);
	got_sig = 0;
	CHECK(raise(SIGUSR1) == 0);
	CHECK(got_sig == 0);
	CHECK(sigpending(&pend) == 0);
	CHECK(sigismember(&pend, SIGUSR1) == 1);
	CHECK(sigprocmask(SIG_UNBLOCK, &blk, NULL) == 0);
	CHECK(got_sig == SIGUSR1);

	/* 3. sigsuspend restores original mask after signal delivery */
	CHECK(sigprocmask(SIG_BLOCK, &blk, NULL) == 0);
	pthread_t thr;
	struct sender_arg sarg = { pthread_self(), SIGUSR1, -1, 15 };
	got_sig = 0;
	CHECK(pthread_create(&thr, NULL, delayed_signal_sender, &sarg) == 0);
	sigset_t empty;
	sigemptyset(&empty);
	CHECK(sigsuspend(&empty) == -1 && errno == EINTR);
	CHECK(got_sig == SIGUSR1);
	pthread_join(thr, NULL);
	sigset_t after;
	CHECK(sigprocmask(SIG_SETMASK, NULL, &after) == 0);
	CHECK(sigismember(&after, SIGUSR1) == 1);
	CHECK(sigprocmask(SIG_UNBLOCK, &blk, NULL) == 0);

	/* 4. sigaltstack + SA_ONSTACK */
	void *alt_mem = mmap(NULL, 16384, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
	CHECK(alt_mem != MAP_FAILED);
	stack_t too_small = { alt_mem, 0, 512 };
	CHECK(sigaltstack(&too_small, NULL) == -1 && errno == ENOMEM);

	stack_t ss = { alt_mem, 0, 16384 };
	CHECK(sigaltstack(&ss, NULL) == 0);
	sa.sa_flags = SA_SIGINFO | SA_ONSTACK;
	CHECK(sigaction(SIGUSR1, &sa, NULL) == 0);
	handler_sp = 0;
	onstack_inside = 0;
	CHECK(raise(SIGUSR1) == 0);
	CHECK(onstack_inside == 1);
	CHECK(handler_sp >= (uintptr_t)alt_mem && handler_sp < (uintptr_t)alt_mem + 16384);

	stack_t dis = { NULL, SS_DISABLE, 0 };
	CHECK(sigaltstack(&dis, NULL) == 0);
	munmap(alt_mem, 16384);

	/* 5. SA_NODEFER and SA_RESETHAND */
	struct sigaction nd;
	memset(&nd, 0, sizeof nd);
	nd.sa_handler = nodefer_handler;
	nd.sa_flags = SA_RESETHAND;
	CHECK(sigaction(SIGUSR2, &nd, NULL) == 0);
	got_sig = 0;
	nested_seen = 1;
	CHECK(raise(SIGUSR2) == 0);
	CHECK(got_sig == 1);
	struct sigaction cur_after;
	CHECK(sigaction(SIGUSR2, NULL, &cur_after) == 0);
	CHECK(cur_after.sa_handler == SIG_DFL);

	nd.sa_flags = SA_NODEFER;
	CHECK(sigaction(SIGUSR2, &nd, NULL) == 0);
	got_sig = 0;
	nested_seen = 0;
	CHECK(raise(SIGUSR2) == 0);
	CHECK(nested_seen == 2 && got_sig == 2);

	struct sigaction ign = { .sa_handler = SIG_IGN };
	CHECK(sigaction(SIGUSR2, &ign, NULL) == 0);
	got_sig = 0;
	CHECK(raise(SIGUSR2) == 0);
	CHECK(got_sig == 0);

	/* SIGKILL/SIGSTOP cannot be caught */
	CHECK(sigaction(SIGKILL, &ign, NULL) == -1 && errno == EINVAL);
	CHECK(sigaction(SIGSTOP, &ign, NULL) == -1 && errno == EINVAL);
	return 0;
}

static int test_thread_and_eintr_restart(void)
{
	/* 1. pthread_kill wakes target thread in sigsuspend with right pthread_self */
	struct sigaction sa;
	memset(&sa, 0, sizeof sa);
	sa.sa_sigaction = basic_info_handler;
	sa.sa_flags = SA_SIGINFO;
	CHECK(sigaction(SIGUSR1, &sa, NULL) == 0);

	sigset_t blk;
	sigemptyset(&blk);
	sigaddset(&blk, SIGUSR1);
	CHECK(pthread_sigmask(SIG_BLOCK, &blk, NULL) == 0);
	got_sig = 0;
	handler_thread = 0;
	pthread_t worker;
	CHECK(pthread_create(&worker, NULL, thread_target_fn, NULL) == 0);
	struct timespec delay = { 0, 20000000L };
	nanosleep(&delay, NULL);
	CHECK(pthread_kill(worker, SIGUSR1) == 0);
	void *res = NULL;
	CHECK(pthread_join(worker, &res) == 0);
	CHECK((uintptr_t)res == 1);

	/* Whole-process delivery must wake the unmasked sibling while the owner blocks SIGUSR1. */
	got_sig = 0;
	handler_thread = 0;
	CHECK(pthread_create(&worker, NULL, thread_target_fn, NULL) == 0);
	nanosleep(&delay, NULL);
	CHECK(kill(getpid(), SIGUSR1) == 0);
	CHECK(pthread_join(worker, &res) == 0);
	CHECK((uintptr_t)res == 1);
	CHECK(pthread_sigmask(SIG_UNBLOCK, &blk, NULL) == 0);
	printf("[SIGNAL] process signal reached the unmasked sibling PASS\n");

	/* 2. nanosleep interrupted by signal -> EINTR + remaining time */
	pthread_t killer;
	struct sender_arg s1 = { pthread_self(), SIGUSR1, -1, 20 };
	got_sig = 0;
	CHECK(pthread_create(&killer, NULL, delayed_signal_sender, &s1) == 0);
	struct timespec req = { 2, 0 }, rem = { 0, 0 };
	CHECK(nanosleep(&req, &rem) == -1 && errno == EINTR);
	CHECK(got_sig == SIGUSR1);
	CHECK(rem.tv_sec >= 1);
	pthread_join(killer, NULL);

	/* 3. poll interrupted by signal -> EINTR */
	int pfd[2];
	CHECK(pipe(pfd) == 0);
	struct sender_arg s2 = { pthread_self(), SIGUSR1, -1, 20 };
	got_sig = 0;
	CHECK(pthread_create(&killer, NULL, delayed_signal_sender, &s2) == 0);
	struct pollfd p = { .fd = pfd[0], .events = POLLIN };
	CHECK(poll(&p, 1, 2000) == -1 && errno == EINTR);
	CHECK(got_sig == SIGUSR1);
	pthread_join(killer, NULL);

	/* 4. read(pipe) WITH SA_RESTART restarts cleanly and reads data */
	sa.sa_flags = SA_SIGINFO | SA_RESTART;
	CHECK(sigaction(SIGUSR1, &sa, NULL) == 0);
	struct sender_arg s3 = { pthread_self(), SIGUSR1, pfd[1], 20 };
	got_sig = 0;
	CHECK(pthread_create(&killer, NULL, delayed_signal_sender, &s3) == 0);
	char c = 0;
	ssize_t n = read(pfd[0], &c, 1);
	CHECK(n == 1 && c == 'Z' && got_sig == SIGUSR1);
	pthread_join(killer, NULL);
	close(pfd[0]);
	close(pfd[1]);
	return 0;
}

static int test_fault_signals_and_kill_child(void)
{
	struct sigaction sa;
	memset(&sa, 0, sizeof sa);
	sa.sa_sigaction = fault_jmp_handler;
	sa.sa_flags = SA_SIGINFO;
	CHECK(sigaction(SIGSEGV, &sa, NULL) == 0);
	CHECK(sigaction(SIGFPE, &sa, NULL) == 0);

	/* 1. Write to a read-only page raises SIGSEGV with SEGV_ACCERR and si_addr. */
	void *ro = mmap(NULL, 4096, PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
	CHECK(ro != MAP_FAILED);
	got_sig = 0;
	if (sigsetjmp(fault_jmp, 1) == 0) {
		volatile int *p = (volatile int *)ro;
		*p = 42;
		CHECK(0);
	}
	CHECK(got_sig == SIGSEGV);
	CHECK(got_code == SEGV_ACCERR);
	CHECK(got_addr == (uintptr_t)ro);
	munmap(ro, 4096);

	/* 2. Integer divide-by-zero SIGFPE caught with FPE_INTDIV */
	got_sig = 0;
	if (sigsetjmp(fault_jmp, 1) == 0) {
		int quotient = 1;
		int remainder = 0;
		const int divisor = 0;
		/* C division by zero is undefined. Execute the faulting instruction. */
		__asm__ volatile ("idivl %2" : "+a"(quotient), "+d"(remainder)
				  : "r"(divisor) : "cc");
		CHECK(0);
	}
	CHECK(got_sig == SIGFPE);
	CHECK(got_code == FPE_INTDIV);

	/* 3. Child terminated by SIGTERM via kill() -> waitpid WIFSIGNALED */
	pid_t child;
	char *argv[] = { "musl_signal", "child-sleep", NULL };
	CHECK(posix_spawn(&child, "/app/musl_signal", NULL, NULL, argv, environ) == 0);
	struct timespec ts = { 0, 20000000L };
	nanosleep(&ts, NULL);
	CHECK(kill(child, SIGTERM) == 0);
	int st = 0;
	CHECK(waitpid(child, &st, 0) == child);
	CHECK(WIFSIGNALED(st) && WTERMSIG(st) == SIGTERM);

	printf("[SIGNAL] POSIX signals PASS\n");
	return 0;
}

int main(int argc, char **argv)
{
	if (argc >= 2 && strcmp(argv[1], "child-sleep") == 0) {
		struct timespec req = { 10, 0 };
		nanosleep(&req, NULL);
		return 0;
	}
	if (test_basic_mask_suspend_altstack() != 0)
		return 1;
	if (test_thread_and_eintr_restart() != 0)
		return 1;
	if (test_fault_signals_and_kill_child() != 0)
		return 1;
	return 0;
}
