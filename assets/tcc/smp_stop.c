/* Check native kill and wait after both threads of a child enter userspace. */
#include <dunit/syscall.h>
#include <errno.h>
#include <pthread.h>
#include <signal.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

extern char **environ;
static int ready_fd;

static void notify_signal(int sig) {
    char byte = (char)sig;
    if (write(ready_fd, &byte, 1) != 1)
        _exit(12);
}

extern long native_call(long number, long arg0, long arg1);
__asm__(
    ".text\n"
    ".globl native_call\n"
    "native_call:\n"
    "mov %rdi, %rax\n"
    "mov %rsi, %rdi\n"
    "mov %rdx, %rsi\n"
    "syscall\n"
    "ret\n"
);

static void *spin(void *arg) {
    int fd = *(int *)arg;
    unsigned char cpu = native_call(SYS_DEBUG_LOG, 6, 0);
    if (cpu >= 64 || write(fd, &cpu, 1) != 1)
        _exit(1);
    for (;;)
        __asm__ volatile("pause");
}

int main(int argc, char **argv) {
    if (argc == 3 && !strcmp(argv[1], "child")) {
        int fd = atoi(argv[2]);
        ready_fd = fd;
        struct sigaction action = {0};
        action.sa_handler = notify_signal;
        sigemptyset(&action.sa_mask);
        if (sigaction(SIGUSR1, &action, NULL))
            return 2;
        pthread_t worker;
        if (pthread_create(&worker, NULL, spin, &fd))
            return 2;
        spin(&fd);
        return 3;
    }
    int single = argc == 2 && !strcmp(argv[1], "single");
    int pipefd[2];
    if (pipe(pipefd))
        return 4;
    char fd_arg[16];
    snprintf(fd_arg, sizeof(fd_arg), "%d", pipefd[1]);
    char *child_args[] = {"/tmp/smp-stop", "child", fd_arg, NULL};
    pid_t child;
    int error = posix_spawn(&child, child_args[0], NULL, NULL, child_args, environ);
    if (error) {
        printf("[SMP-STOP] spawn error=%d\n", error);
        return 5;
    }
    close(pipefd[1]);
    unsigned char cpus[2];
    for (int i = 0; i < 2; ++i)
        if (read(pipefd[0], &cpus[i], 1) != 1)
            return 6;
    long sender = native_call(SYS_DEBUG_LOG, 6, 0);
    if (sender < 0 || sender > 63 || (!single && sender == cpus[0] && sender == cpus[1]))
        return 7;
    char delivered;
    if (kill(child, SIGUSR1) || read(pipefd[0], &delivered, 1) != 1 || delivered != SIGUSR1)
        return 12;
    if (native_call(SYS_KILL_PROCESS, child, 0))
        return 8;
    struct { int kind, code; } status;
    for (int attempt = 0; attempt < 100; ++attempt) {
        long waited = native_call(SYS_WAIT_PROCESS, child, (long)&status);
        if (waited == child && status.kind == 0 && status.code == -9) {
            char byte;
            if (read(pipefd[0], &byte, 1) != 0)
                return 9;
            close(pipefd[0]);
            printf("[SMP-STOP] sender=%ld child_cpus=%u,%u kill/wait and fd retirement OK\n",
                   sender, cpus[0], cpus[1]);
            return 0;
        }
        if (waited != -EAGAIN)
            return 10;
        usleep(10000);
    }
    return 11;
}
