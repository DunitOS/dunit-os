#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include "native.h"

#include <errno.h>
#include <sys/random.h>

static volatile sig_atomic_t signal_sender;

static void record_sender(int signal, siginfo_t *info, void *unused)
{
    (void)unused;
    if (signal == SIGUSR1 && info && info->si_code == SI_USER)
        signal_sender = info->si_pid;
}

int runtime_posix_nonce(void *bytes, size_t count)
{
    return getrandom(bytes, count, 0) == (ssize_t)count ? 0 : -1;
}

int runtime_posix_block_signal(sigset_t *original)
{
    sigset_t blocked;
    struct sigaction action = {0};
    action.sa_sigaction = record_sender;
    action.sa_flags = SA_SIGINFO;
    if (sigemptyset(&blocked) != 0 || sigaddset(&blocked, SIGUSR1) != 0 ||
        sigemptyset(&action.sa_mask) != 0 || sigprocmask(SIG_BLOCK, &blocked, original) != 0)
        return -1;
    return sigaction(SIGUSR1, &action, NULL);
}

int runtime_posix_receive_signal(const sigset_t *original, pid_t expected_parent)
{
    sigset_t pending, active = *original;
    if (sigpending(&pending) != 0 || signal_sender != 0 || sigismember(&pending, SIGUSR1) != 1 ||
        sigdelset(&active, SIGUSR1) != 0)
        return -1;

    errno = 0;
    const int interrupted = sigsuspend(&active) == -1 && errno == EINTR;
    const int restored = sigprocmask(SIG_SETMASK, original, NULL);
    return interrupted && restored == 0 && signal_sender == expected_parent ? 0 : -1;
}
