#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <signal.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/random.h>
#include <sys/wait.h>
#include <unistd.h>

#include "cpp20_posix_chain_ipc.h"

namespace {
constexpr size_t token_size = 16;
constexpr char ready_value = 'R';
volatile sig_atomic_t caught = 0;

#define CHECK(condition) do { \
    if (!(condition)) { \
        fprintf(stderr, "[POSIX-CHAIN] FAIL: %s (errno=%d)\n", #condition, errno); \
        return 1; \
    } \
} while (false)

struct File {
    explicit File(int value) : fd(value) {}
    File(const File &) = delete;
    File &operator=(const File &) = delete;

    ~File() {
        if (fd >= 0)
            close(fd);
    }

    int close_now() {
        const int old = fd;
        fd = -1;
        return close(old);
    }

    int fd;
};

struct Child {
    explicit Child(pid_t value) : pid(value) {}
    Child(const Child &) = delete;
    Child &operator=(const Child &) = delete;

    pid_t wait(int *status) {
        pid_t result;
        do {
            result = waitpid(pid, status, 0);
        } while (result < 0 && errno == EINTR);
        if (result == pid)
            pid = 0;
        return result;
    }

    ~Child() {
        if (pid > 0) {
            kill(pid, SIGKILL);
            int unused = 0;
            wait(&unused);
        }
    }

    pid_t pid;
};

void capture(int signal) {
    caught = signal;
}

template <typename Receive>
long receive_after_event(Receive receive) {
    long result = receive();
    if (result < 0 && errno == EAGAIN && chain_wait() == 0)
        result = receive();
    return result;
}

int receiver(const char *parent_text) {
    char *end = nullptr;
    errno = 0;
    const long expected_parent = strtol(parent_text, &end, 10);
    CHECK(errno == 0 && end != parent_text && *end == '\0' &&
          expected_parent > 0 && expected_parent <= INT_MAX);
    const auto parent = static_cast<uint32_t>(expected_parent);

    sigset_t blocked{}, original{};
    CHECK(sigemptyset(&blocked) == 0);
    CHECK(sigaddset(&blocked, SIGUSR1) == 0);
    CHECK(sigprocmask(SIG_BLOCK, &blocked, &original) == 0);
    struct sigaction action{};
    action.sa_handler = capture;
    CHECK(sigemptyset(&action.sa_mask) == 0);
    CHECK(sigaction(SIGUSR1, &action, nullptr) == 0);
    CHECK(chain_send(parent, &ready_value, sizeof(ready_value)) == sizeof(ready_value));

    unsigned char expected[token_size]{};
    uint32_t sender = 0, descriptor = UINT32_MAX, count = 1;
    const long received = receive_after_event([&] {
        count = 1;
        return chain_receive_fd(expected, sizeof(expected), &sender, &descriptor, &count);
    });
    // A successful receive can install the fd even when the message fails
    // the sender or payload-length checks below. Own it before rejecting it.
    const bool installed = received >= 0 && count == 1 && descriptor <= INT_MAX;
    File pipe(installed ? static_cast<int>(descriptor) : -1);
    CHECK(received == sizeof(expected) && sender == parent && pipe.fd >= 0);
    const int fd_flags = fcntl(pipe.fd, F_GETFD);
    CHECK(fd_flags >= 0 && (fd_flags & FD_CLOEXEC) != 0);

    // Sender queued the signal before transferring the fd. It must remain
    // pending through native IPC receipt and be delivered by sigsuspend.
    sigset_t pending{};
    CHECK(sigpending(&pending) == 0);
    CHECK(caught == 0 && sigismember(&pending, SIGUSR1) == 1);
    sigset_t temporary = original;
    CHECK(sigdelset(&temporary, SIGUSR1) == 0);
    errno = 0;
    CHECK(sigsuspend(&temporary) == -1 && errno == EINTR && caught == SIGUSR1);
    CHECK(sigprocmask(SIG_SETMASK, &original, nullptr) == 0);

    unsigned char actual[token_size]{};
    CHECK(read(pipe.fd, actual, sizeof(actual)) == sizeof(actual));
    CHECK(memcmp(actual, expected, sizeof(actual)) == 0);
    char extra = 0;
    CHECK(read(pipe.fd, &extra, sizeof(extra)) == 0);
    CHECK(pipe.close_now() == 0);
    return 0;
}

int sender(char *guest_path, bool pie) {
    unsigned char token[token_size]{};
    // Opaque payload only: no statistical or security claim about the bytes.
    CHECK(getrandom(token, sizeof(token), 0) == sizeof(token));

    int ends[2];
    CHECK(pipe2(ends, O_CLOEXEC) == 0);
    File reader(ends[0]), writer(ends[1]);
    CHECK(write(writer.fd, token, sizeof(token)) == sizeof(token));
    CHECK(writer.close_now() == 0);

    char parent_text[32]{};
    const int length = snprintf(parent_text, sizeof(parent_text), "%d", getpid());
    CHECK(length > 0 && static_cast<size_t>(length) < sizeof(parent_text));
    char child_mode[] = "child";
    char *args[] = {guest_path, child_mode, parent_text, nullptr};
    posix_spawn_file_actions_t actions;
    CHECK(posix_spawn_file_actions_init(&actions) == 0);
    int status = posix_spawn_file_actions_addclose(&actions, reader.fd);
    pid_t child_pid = 0;
    if (status == 0)
        status = posix_spawn(&child_pid, guest_path, &actions, nullptr, args, environ);
    const int destroyed = posix_spawn_file_actions_destroy(&actions);
    Child child(child_pid);
    CHECK(status == 0 && child_pid > 0 && destroyed == 0);

    uint32_t replied_pid = 0;
    char ready = '\0';
    CHECK(receive_after_event([&] { return chain_receive(&ready, sizeof(ready), &replied_pid); }) ==
          sizeof(ready));
    CHECK(ready == ready_value && replied_pid == static_cast<uint32_t>(child_pid));
    CHECK(kill(child_pid, SIGUSR1) == 0);
    CHECK(chain_send_fd(static_cast<uint32_t>(child_pid), static_cast<uint32_t>(reader.fd),
                        token, sizeof(token)) == sizeof(token));
    CHECK(reader.close_now() == 0);

    CHECK(child.wait(&status) == child_pid && WIFEXITED(status) && WEXITSTATUS(status) == 0);
    const char *line = pie ? "[POSIX-CHAIN] pie signal-gated descriptor payload passed\n"
                           : "[POSIX-CHAIN] static signal-gated descriptor payload passed\n";
    const auto size = strlen(line);
    CHECK(write(STDOUT_FILENO, line, size) == static_cast<ssize_t>(size));
    return 0;
}
} // namespace

int main(int argc, char **argv) {
    if (argc == 3 && strcmp(argv[1], "child") == 0)
        return receiver(argv[2]);
    CHECK(argc == 2);
    char static_path[] = "/app/cpp20_posix_static";
    char pie_path[] = "/app/cpp20_posix_pie";
    if (strcmp(argv[1], "static") == 0)
        return sender(static_path, false);
    CHECK(strcmp(argv[1], "pie") == 0);
    return sender(pie_path, true);
}
