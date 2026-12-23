#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include "fixture.h"
#include "frame.h"
#include "native.h"
#include "cpp20_posix_chain_ipc.h"

#include <cerrno>
#include <climits>
#include <cstdio>
#include <cstring>
#include <dlfcn.h>
#include <exception>
#include <fcntl.h>
#include <link.h>
#include <spawn.h>
#include <stdexcept>
#include <sys/wait.h>

namespace {
using namespace integrated;
using namespace runtime_posix;
#if INTEGRATED_DYNAMIC
char app_path[] = "/app/cpp20_integrated_pie";
constexpr char mode[] = "pie";
constexpr char expected_trace[] = "CUAVRBTJXD";
constexpr char success[] = "[SDK-INTEGRATED] PIE plugin, TLS, POSIX and runtime passed\n";
#else
char app_path[] = "/app/cpp20_integrated_static";
constexpr char mode[] = "static";
constexpr char expected_trace[] = "CUAVRBTJSD";
constexpr char success[] = "[SDK-INTEGRATED] static archive, TLS, POSIX and runtime passed\n";
#endif
char child_arg[] = "--worker";
constexpr char ready = 'R';
constexpr char task = 'W';

int fail(const char *phase, int detail = 0)
{
    std::fprintf(stderr, "[SDK-INTEGRATED] FAIL %s detail=%d errno=%d\n", phase, detail, errno);
    return 1;
}
#define CHECK(expr, phase) do { if (!(expr)) return fail(phase); } while (false)

struct File {
    explicit File(int fd) : fd(fd) {}
    File(const File &) = delete;
    File &operator=(const File &) = delete;
    ~File() { if (fd >= 0) ::close(fd); }
    bool shut() {
        const int known = fd;
        fd = -1;
        return ::close(known) == 0;
    }
    int fd;
};

struct Child {
    explicit Child(pid_t pid) : pid(pid) {}
    Child(const Child &) = delete;
    Child &operator=(const Child &) = delete;
    bool wait() {
        int status = 0;
        pid_t got;
        do { got = ::waitpid(pid, &status, 0); } while (got < 0 && errno == EINTR);
        if (got != pid)
            return false;
        pid = 0;
        return WIFEXITED(status) && WEXITSTATUS(status) == 0;
    }
    ~Child() {
        if (pid > 0) {
            ::kill(pid, SIGKILL);
            wait();
        }
    }
    pid_t pid;
};

struct Spawn {
    posix_spawn_file_actions_t actions{};
    int init = posix_spawn_file_actions_init(&actions);
    Spawn(const Spawn &) = delete;
    Spawn &operator=(const Spawn &) = delete;
    Spawn() = default;
    ~Spawn() { if (init == 0) posix_spawn_file_actions_destroy(&actions); }
};

template <class Receive> long after_event(Receive receive)
{
    const long value = receive();
    return value < 0 && errno == EAGAIN && chain_wait() == 0 ? receive() : value;
}

bool positive(const char *text, int &value)
{
    const char *end = text + std::strlen(text);
    const auto parsed = std::from_chars(text, end, value);
    return parsed.ec == std::errc{} && parsed.ptr == end && value > 0;
}

template <std::size_t N> bool through_eof(int fd, char (&bytes)[N], std::size_t &size)
{
    size = 0;
    while (size < N) {
        const auto n = ::read(fd, bytes + size, N - size);
        if (n < 0 && errno == EINTR)
            continue;
        if (n < 0)
            return false;
        if (n == 0)
            return true;
        size += static_cast<std::size_t>(n);
    }
    return false; // Full extra-byte capacity: do not count truncation as EOF.
}

[[clang::noinline]] void app_throw()
{
    throw std::logic_error(reverse_message);
}

[[clang::noinline]] bool app_probe(Probe probe)
{
    try {
        probe(false, app_throw);
        return false;
    } catch (const std::exception &error) {
        if (!dynamic_cast<const std::runtime_error *>(&error) ||
            dynamic_cast<const std::logic_error *>(&error) ||
            error.what() != std::string_view(forward_message))
            return false;
        trace('A');
    }
    try {
        probe(true, app_throw);
        return false;
    } catch (const std::exception &error) {
        if (!dynamic_cast<const std::logic_error *>(&error) ||
            dynamic_cast<const std::runtime_error *>(&error) ||
            error.what() != std::string_view(reverse_message))
            return false;
        trace('B');
    }
    return true;
}

#if INTEGRATED_DYNAMIC
int count_mapping(dl_phdr_info *info, size_t, void *count)
{
    if (info->dlpi_name && std::strcmp(info->dlpi_name, plugin_path) == 0)
        ++*static_cast<int *>(count);
    return 0;
}

int mapped_plugins()
{
    int count = 0;
    dl_iterate_phdr(count_mapping, &count);
    return count;
}
#endif

bool runtime()
{
#if INTEGRATED_DYNAMIC
    if (mapped_plugins() != 0)
        return false;
    void *handle = dlopen(plugin_path, RTLD_LOCAL | RTLD_NOW);
    if (!handle)
        return false;
    (void)dlerror();
    void *entry = dlsym(handle, entry_name);
    const bool found = dlerror() == nullptr && entry != nullptr;
    Dl_info owner{};
    const bool exact_owner = found && dladdr(entry, &owner) != 0 && owner.dli_fname &&
                             std::strcmp(owner.dli_fname, plugin_path) == 0;
    const bool ok = exact_owner && mapped_plugins() == 1 && reinterpret_cast<Run>(entry)(app_probe);
    const int closed = dlclose(handle);
    // Never call a closed handle/symbol. This musl keeps the plugin resident.
    if (!ok || closed != 0 || mapped_plugins() != 1)
        return false;
    trace('X');
#else
    if (!dunit_integrated_run(app_probe))
        return false;
    trace('S');
#endif
    return true;
}

int worker(const char *parent_text, const char *fd_text)
{
    int parent = 0, inherited = 0;
    CHECK(positive(parent_text, parent) && positive(fd_text, inherited), "worker argv");
    CHECK(fcntl(inherited, F_GETFD) == -1 && errno == EBADF, "read descriptor inherited");
    sigset_t original{};
    CHECK(runtime_posix_block_signal(&original) == 0, "block SIGUSR1");
    CHECK(chain_send(parent, &ready, sizeof(ready)) == static_cast<long>(sizeof(ready)), "ready IPC");

    uint32_t sender = 0, fd = UINT32_MAX, count = 1;
    char request_code = 0;
    const auto received = after_event([&] {
        count = 1;
        return chain_receive_fd(&request_code, sizeof(request_code), &sender, &fd, &count);
    });
    File input(received >= 0 && count == 1 && fd <= INT_MAX ? static_cast<int>(fd) : -1);
    CHECK(received == static_cast<long>(sizeof(task)) && request_code == task && sender == static_cast<uint32_t>(parent) &&
          input.fd >= 0, "kernel IPC sender or descriptor");
    CHECK(fcntl(input.fd, F_GETFD) == FD_CLOEXEC, "received fd is not CLOEXEC");
    CHECK(runtime_posix_receive_signal(&original, parent) == 0, "kernel signal sender or pending delivery");
    char bytes[max_frame + 1];
    std::size_t size = 0;
    CHECK(through_eof(input.fd, bytes, size) && input.shut(), "read bounded request through real EOF");
    const auto reply = sorted_reply({bytes, size});
    CHECK(reply.has_value() && runtime(), "request codec or same-transaction C++ workload");
    CHECK(chain_send(parent, reply->data(), reply->size()) == static_cast<long>(reply->size()), "reply IPC");
    return 0; // Process atexit writes D, then the report pipe reaches EOF.
}

int parent()
{
    Nonce nonce{};
    CHECK(runtime_posix_nonce(nonce.data(), nonce.size()) == 0, "native getrandom");
    int ends[2], report[2];
    CHECK(pipe2(ends, O_CLOEXEC) == 0, "task pipe");
    File input(ends[0]), output(ends[1]);
    CHECK(pipe2(report, O_CLOEXEC) == 0, "report pipe");
    File report_in(report[0]), report_out(report[1]);
    CHECK(input.fd > STDERR_FILENO && report_in.fd > STDERR_FILENO && report_out.fd > STDERR_FILENO,
          "private pipes overlap terminal descriptors");
    const auto request_bytes = request(nonce);
    CHECK(::write(output.fd, request_bytes.data(), request_bytes.size()) ==
              static_cast<ssize_t>(request_bytes.size()) && output.shut(), "send request bytes and close writer");

    const pid_t parent_pid = ::getpid();
    char parent_text[32]{}, fd_text[32]{};
    CHECK(parent_pid > 0 && std::to_chars(parent_text, parent_text + sizeof(parent_text) - 1, parent_pid).ec ==
                               std::errc{} &&
          std::to_chars(fd_text, fd_text + sizeof(fd_text) - 1, input.fd).ec == std::errc{}, "encode spawn argv");
    Spawn spawn;
    CHECK(spawn.init == 0, "init child fd actions");
    int rc = posix_spawn_file_actions_addclose(&spawn.actions, input.fd);
    if (rc == 0) rc = posix_spawn_file_actions_addclose(&spawn.actions, report_in.fd);
    if (rc == 0) rc = posix_spawn_file_actions_adddup2(&spawn.actions, report_out.fd, STDOUT_FILENO);
    if (rc == 0) rc = posix_spawn_file_actions_addclose(&spawn.actions, report_out.fd);
    if (rc != 0) return fail("configure private child descriptors", rc);
    char *args[] = {app_path, child_arg, parent_text, fd_text, nullptr};
    char *environment[] = {nullptr}; // Absolute self path; no inherited loader settings.
    pid_t pid = 0;
    rc = posix_spawn(&pid, app_path, &spawn.actions, nullptr, args, environment);
    if (rc != 0) return fail("spawn absolute self path", rc);
    CHECK(pid > 0 && pid != parent_pid, "invalid spawned child PID");
    Child child(pid);
    CHECK(report_out.shut(), "close report writer in parent");

    uint32_t sender = 0;
    char command = 0;
    CHECK(after_event([&] { return chain_receive(&command, sizeof(command), &sender); }) == static_cast<long>(sizeof(ready)) &&
          command == ready && sender == static_cast<uint32_t>(pid), "authenticate child ready IPC");
    CHECK(kill(pid, SIGUSR1) == 0, "queue parent signal");
    CHECK(chain_send_fd(pid, input.fd, &task, sizeof(task)) == static_cast<long>(sizeof(task)) && input.shut(),
          "send task descriptor and close local copy");
    char reply[max_frame + 1];
    sender = 0;
    const auto size = after_event([&] { return chain_receive(reply, sizeof(reply), &sender); });
    CHECK(size > 0 && size <= static_cast<long>(max_frame) && sender == static_cast<uint32_t>(pid) &&
          valid_reply({reply, static_cast<std::size_t>(size)}, nonce), "authenticate exact reply and token");

    char bytes[sizeof(expected_trace)]{};
    std::size_t length = 0;
    CHECK(through_eof(report_in.fd, bytes, length) && report_in.shut(), "read lifecycle through real EOF");
    CHECK(length == sizeof(expected_trace) - 1 && std::memcmp(bytes, expected_trace, length) == 0,
          "unexpected constructor/cleanup/rethrow/TLS/process-exit order");
    CHECK(child.wait(), "reap exact child with status 0");
    char evidence[144];
    const int count = std::snprintf(evidence, sizeof(evidence),
        "[SDK-INTEGRATED] %s parent=%ld child=%ld trace=%s\n", mode,
        static_cast<long>(parent_pid), static_cast<long>(pid), expected_trace);
    CHECK(count > 0 && static_cast<std::size_t>(count) < sizeof(evidence) &&
          ::write(STDOUT_FILENO, evidence, static_cast<std::size_t>(count)) == count && serial(success),
          "write complete serial evidence lines");
    return 0;
}
} // namespace

int main(int argc, char **argv)
{
    if (argc == 4 && std::strcmp(argv[1], child_arg) == 0)
        return worker(argv[2], argv[3]);
    return argc == 1 ? parent() : fail("unexpected argv");
}
