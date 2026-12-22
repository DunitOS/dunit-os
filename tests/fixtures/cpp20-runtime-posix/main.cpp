#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include "frame.h"
#include "native.h"
#include "cpp20_posix_chain_ipc.h"

#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <spawn.h>
#include <stdio.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

namespace {
using namespace runtime_posix;
constexpr char ready = 'R';
constexpr char task = 'W';
char static_path[] = "/app/cpp20_runtime_posix_static";
char pie_path[] = "/app/cpp20_runtime_posix_pie";
char worker_arg[] = "--worker";

int fail(const char *stage)
{
    fprintf(stderr, "[CPP20-RUNTIME-POSIX] FAIL %s (errno=%d)\n", stage, errno);
    return 1;
}

#define CHECK(test, stage) do { if (!(test)) return fail(stage); } while (false)

struct File {
    explicit File(int fd) : fd(fd) {}
    File(const File &) = delete;
    File &operator=(const File &) = delete;
    ~File() { if (fd >= 0) close(fd); }

    bool close_now()
    {
        const int known = fd;
        fd = -1;
        return close(known) == 0;
    }

    int fd;
};

struct Worker {
    explicit Worker(pid_t pid) : pid(pid) {}
    Worker(const Worker &) = delete;
    Worker &operator=(const Worker &) = delete;

    bool wait()
    {
        int status = 0;
        pid_t got;
        do {
            got = waitpid(pid, &status, 0);
        } while (got < 0 && errno == EINTR);
        if (got != pid)
            return false;
        pid = 0;
        return WIFEXITED(status) && WEXITSTATUS(status) == 0;
    }

    ~Worker()
    {
        if (pid > 0) {
            kill(pid, SIGKILL);
            wait();
        }
    }

    pid_t pid;
};

template <typename Receive>
long after_event(Receive receive)
{
    long result = receive();
    if (result < 0 && errno == EAGAIN && chain_wait() == 0)
        result = receive();
    return result;
}

bool parse_positive(const char *text, int &value)
{
    const char *end = text + strlen(text);
    const auto parsed = std::from_chars(text, end, value);
    return parsed.ec == std::errc{} && parsed.ptr == end && value > 0;
}

int run_worker(const char *parent_text, const char *fd_text)
{
    int parent = 0, inherited_fd = 0;
    CHECK(parse_positive(parent_text, parent) && parse_positive(fd_text, inherited_fd), "worker argv");
    CHECK(fcntl(inherited_fd, F_GETFD) == -1 && errno == EBADF, "descriptor inherited at spawn");
    sigset_t original{};
    CHECK(runtime_posix_block_signal(&original) == 0, "block SIGUSR1");
    CHECK(chain_send(parent, &ready, sizeof(ready)) == sizeof(ready), "ready IPC");

    uint32_t sender = 0, received_fd = UINT32_MAX, count = 1;
    char command = 0;
    const long received = after_event([&] {
        count = 1;
        return chain_receive_fd(&command, sizeof(command), &sender, &received_fd, &count);
    });
    File input(received >= 0 && count == 1 && received_fd <= INT_MAX ? static_cast<int>(received_fd) : -1);
    CHECK(received == sizeof(task) && command == task && sender == static_cast<uint32_t>(parent) &&
          input.fd >= 0, "kernel IPC sender or descriptor");
    CHECK(fcntl(input.fd, F_GETFD) == FD_CLOEXEC, "received FD_CLOEXEC");
    CHECK(runtime_posix_receive_signal(&original, parent) == 0, "SIGUSR1 sender or pending/delivery state");

    char bytes[max_frame + 1];
    size_t size = 0;
    while (size < sizeof(bytes)) {
        const auto n = read(input.fd, bytes + size, sizeof(bytes) - size);
        if (n < 0 && errno == EINTR)
            continue;
        CHECK(n >= 0, "read transferred descriptor");
        if (n == 0)
            break;
        size += static_cast<size_t>(n);
    }
    CHECK(size <= max_frame && input.close_now(), "payload bounds, EOF or close");
    const auto reply = sorted_reply({bytes, size});
    CHECK(reply && chain_send(parent, reply->data(), reply->size()) == static_cast<long>(reply->size()),
          "C++ frame codec or reply IPC");
    return 0;
}

int run_parent(char *path, bool pie)
{
    Nonce nonce{};
    CHECK(runtime_posix_nonce(nonce.data(), nonce.size()) == 0, "native getrandom");
    int ends[2];
    CHECK(pipe2(ends, O_CLOEXEC) == 0, "private pipe");
    File input(ends[0]), output(ends[1]);
    const auto data = request(nonce);
    CHECK(write(output.fd, data.data(), data.size()) == static_cast<ssize_t>(data.size()) &&
          output.close_now(), "write nonce-backed request and close writer");

    char parent[32]{}, fd[32]{};
    CHECK(std::to_chars(parent, parent + sizeof(parent) - 1, getpid()).ec == std::errc{} &&
          std::to_chars(fd, fd + sizeof(fd) - 1, input.fd).ec == std::errc{}, "encode spawn metadata");
    char *args[] = {path, worker_arg, parent, fd, nullptr};
    posix_spawn_file_actions_t actions;
    CHECK(posix_spawn_file_actions_init(&actions) == 0, "init spawn actions");
    int result = posix_spawn_file_actions_addclose(&actions, input.fd);
    pid_t pid = 0;
    if (result == 0)
        result = posix_spawn(&pid, path, &actions, nullptr, args, environ);
    const int destroyed = posix_spawn_file_actions_destroy(&actions);
    Worker child(pid);
    CHECK(result == 0 && destroyed == 0 && pid > 0, "spawn isolated worker");

    uint32_t sender = 0;
    char status = 0;
    CHECK(after_event([&] { return chain_receive(&status, sizeof(status), &sender); }) == sizeof(ready) &&
          status == ready && sender == static_cast<uint32_t>(pid), "authenticate ready IPC sender");
    CHECK(kill(pid, SIGUSR1) == 0, "queue parent SIGUSR1");
    CHECK(chain_send_fd(pid, input.fd, &task, sizeof(task)) == sizeof(task) && input.close_now(),
          "send descriptor and close local copy");

    sender = 0;
    char reply[max_frame + 1];
    const auto size = after_event([&] { return chain_receive(reply, sizeof(reply), &sender); });
    CHECK(size > 0 && size <= static_cast<long>(max_frame) && sender == static_cast<uint32_t>(pid) &&
          valid_reply({reply, static_cast<size_t>(size)}, nonce), "authenticate reply and canonical sorted values");
    CHECK(child.wait(), "worker exit status");
    puts(pie ? "[CPP20-RUNTIME-POSIX] PIE verified signal, FD and sorted reply"
             : "[CPP20-RUNTIME-POSIX] static verified signal, FD and sorted reply");
    return 0;
}
}  // namespace

int main(int argc, char **argv)
{
    if (argc == 4 && strcmp(argv[1], worker_arg) == 0)
        return run_worker(argv[2], argv[3]);
    if (argc == 2 && strcmp(argv[1], "static") == 0)
        return run_parent(static_path, false);
    if (argc == 2 && strcmp(argv[1], "pie") == 0)
        return run_parent(pie_path, true);
    return fail("expected static or pie");
}
