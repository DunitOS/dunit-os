#include "tls.h"

#include <condition_variable>
#include <errno.h>
#include <mutex>
#include <pthread.h>
#include <signal.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

extern char **environ;

namespace {
int trace_fd = -1;

[[noreturn]] void fail(const char *check, int line) {
    fprintf(stderr, "[CPP20-NATIVE-TLS] FAIL line=%d: %s\n", line, check);
    _Exit(93);
}

#define CHECK(expr) do { if (!(expr)) fail(#expr, __LINE__); } while (false)

void trace(char tag) {
    CHECK(write(trace_fd, &tag, 1) == 1);
}

struct GlobalNote {
    char tag;
    ~GlobalNote() { trace(tag); }
};

void earlier_global() { static GlobalNote note{'E'}; }
void later_global() { static GlobalNote note{'G'}; }
void exit_note() { trace('X'); }
void quick_note() { trace('Q'); }

struct WorkerState {
    pthread_barrier_t handoff{};
    pthread_key_t key{};
    unsigned key_visits = 0;
    bool explicit_exit;
};

void late_key(void *ptr) {
    auto &state = *static_cast<WorkerState *>(ptr);
    if (state.key_visits++ == 0) {
        trace('K');
        dunit_tls_fixture_touch(3, trace_fd, 'L', false);
        CHECK(pthread_setspecific(state.key, ptr) == 0);
    } else {
        CHECK(state.key_visits == 2);
        trace('k');
    }
}

void barrier(pthread_barrier_t &handoff) {
    const int rc = pthread_barrier_wait(&handoff);
    CHECK(rc == 0 || rc == PTHREAD_BARRIER_SERIAL_THREAD);
}

void *worker(void *ptr) {
    auto &state = *static_cast<WorkerState *>(ptr);
    dunit_tls_fixture_touch(0, trace_fd, 'A', false);
    dunit_tls_fixture_touch(1, trace_fd, 'B', true);
    CHECK(pthread_setspecific(state.key, ptr) == 0);
    barrier(state.handoff);
    barrier(state.handoff);
    if (state.explicit_exit)
        pthread_exit(ptr);
    return ptr;
}

void worker_case(bool explicit_exit) {
    WorkerState state{.explicit_exit = explicit_exit};
    CHECK(pthread_key_create(&state.key, late_key) == 0);
    CHECK(pthread_barrier_init(&state.handoff, nullptr, 2) == 0);
    pthread_t tid{};
    CHECK(pthread_create(&tid, nullptr, worker, &state) == 0);
    barrier(state.handoff);
    CHECK(pthread_cancel(tid) == ENOTSUP);
    int prior = 17;
    CHECK(pthread_setcanceltype(PTHREAD_CANCEL_ASYNCHRONOUS, &prior) == ENOTSUP && prior == 17);
    barrier(state.handoff);
    void *result = nullptr;
    CHECK(pthread_join(tid, &result) == 0 && result == &state && state.key_visits == 2);
    CHECK(pthread_key_delete(state.key) == 0);
    CHECK(pthread_barrier_destroy(&state.handoff) == 0);
    trace(explicit_exit ? 'P' : 'J');
}

struct NotifyState {
    std::mutex lock;
    std::condition_variable changed;
    bool ready = false;
};

void *notify_worker(void *ptr) {
    auto &state = *static_cast<NotifyState *>(ptr);
    std::unique_lock lock(state.lock);
    dunit_tls_fixture_touch(0, trace_fd, 'T', false);
    state.ready = true;
    std::notify_all_at_thread_exit(state.changed, std::move(lock));
    return nullptr;
}

void notify_case() {
    NotifyState state;
    pthread_t tid{};
    {
        std::unique_lock lock(state.lock);
        CHECK(pthread_create(&tid, nullptr, notify_worker, &state) == 0);
        state.changed.wait(lock, [&state] { return state.ready; });
        // Only the deferred notification releases the worker's lock.
        trace('N');
    }
    CHECK(pthread_join(tid, nullptr) == 0);
}

int child(const char *name) {
    if (!strcmp(name, "workers")) {
        worker_case(false);
        worker_case(true);
        notify_case();
        return 0;
    }

    CHECK(atexit(exit_note) == 0);
    earlier_global();
    dunit_tls_fixture_touch(0, trace_fd, 'M', false);
    later_global();
    dunit_tls_fixture_touch(1, trace_fd, 'D', false);

    if (!strcmp(name, "return"))
        return 0;
    if (!strcmp(name, "exit"))
        exit(23);
    if (!strcmp(name, "last")) {
        WorkerState state{.explicit_exit = true};
        CHECK(pthread_key_create(&state.key, late_key) == 0);
        CHECK(pthread_setspecific(state.key, &state) == 0);
        pthread_exit(nullptr);
    }
    if (!strcmp(name, "fast")) {
        trace('F');
        _Exit(37);
    }
    if (!strcmp(name, "quick")) {
        CHECK(at_quick_exit(quick_note) == 0);
        trace('q');
        quick_exit(38);
    }
    CHECK(!strcmp(name, "abort"));
    sigset_t unblocked;
    CHECK(sigemptyset(&unblocked) == 0 && sigaddset(&unblocked, SIGABRT) == 0);
    CHECK(sigprocmask(SIG_UNBLOCK, &unblocked, nullptr) == 0);
    trace('!');
    abort();
}

struct Expect {
    const char *name;
    const char *trace;
    int status;
    bool signaled = false;
};

void run(char *path, const Expect &expected) {
    int fds[2];
    CHECK(pipe(fds) == 0);
    char descriptor[16]{};
    const int size = snprintf(descriptor, sizeof(descriptor), "%d", fds[1]);
    CHECK(size > 0 && static_cast<size_t>(size) < sizeof(descriptor));
    char *args[]{path, const_cast<char *>(expected.name), descriptor, nullptr};
    posix_spawn_file_actions_t actions;
    CHECK(posix_spawn_file_actions_init(&actions) == 0);
    CHECK(posix_spawn_file_actions_addclose(&actions, fds[0]) == 0);
    pid_t pid = 0;
    const int spawned = posix_spawn(&pid, path, &actions, nullptr, args, environ);
    CHECK(posix_spawn_file_actions_destroy(&actions) == 0);
    const int close_status = close(fds[1]);
    const int close_error = close_status == 0 ? 0 : errno;
    if (close_status != 0)
        fprintf(stderr, "[CPP20-NATIVE-TLS] FAIL close writer case=%s status=%d errno=%d\n",
                expected.name, close_status, close_error);
    if (spawned != 0)
        fprintf(stderr, "[CPP20-NATIVE-TLS] FAIL spawn case=%s path=%s errno=%d\n",
                expected.name, path, spawned);
    if (spawned == 0 && pid <= 0)
        fprintf(stderr, "[CPP20-NATIVE-TLS] FAIL spawn result case=%s path=%s pid=%d\n",
                expected.name, path, pid);
    if (close_status != 0 || spawned != 0 || pid <= 0)
        _Exit(93);
    int status = 0;
    CHECK(waitpid(pid, &status, 0) == pid);
    char actual[32]{};
    size_t used = 0;
    while (used < sizeof(actual) - 1) {
        const auto count = read(fds[0], actual + used, sizeof(actual) - 1 - used);
        CHECK(count >= 0);
        if (count == 0)
            break;
        used += static_cast<size_t>(count);
    }
    CHECK(close(fds[0]) == 0);
    if (strcmp(actual, expected.trace) ||
        (expected.signaled ? !WIFSIGNALED(status) || WTERMSIG(status) != expected.status
                           : !WIFEXITED(status) || WEXITSTATUS(status) != expected.status)) {
        fprintf(stderr, "[CPP20-NATIVE-TLS] FAIL %s: trace '%s' vs '%s', status=%d\n",
                expected.name, actual, expected.trace, status);
        _Exit(92);
    }
}

void line(const char *output) {
    const auto size = strlen(output);
    CHECK(write(STDOUT_FILENO, output, size) == static_cast<ssize_t>(size));
}
} // namespace

int main(int argc, char **argv) {
    if (argc == 3) {
        char *end = nullptr;
        const long fd = strtol(argv[2], &end, 10);
        CHECK(end && !*end && fd > STDERR_FILENO && fd < 1024);
        trace_fd = static_cast<int>(fd);
        return child(argv[1]);
    }

    CHECK(argc == 2);
    const bool pie = !strcmp(argv[1], "pie");
    CHECK(pie || !strcmp(argv[1], "static"));
    // Terminal reports a basename in argv[0], but posix_spawn does not
    // search /app or PATH. Use the exact mode-specific fixture location.
    char static_path[] = "/app/cpp20_native_tls_static";
    char pie_path[] = "/app/cpp20_native_tls_pie";
    char *const path = pie ? pie_path : static_path;
    run(path, {"return", "DMGEX", 0});
    run(path, {"exit", "DMGEX", 23});
    // The Dunit process leader's kernel exit cancels siblings. Exercise the
    // real sole-pthread path, not an unsupported secondary-after-leader case.
    run(path, {"last", "DMKkLGEX", 0});
    run(path, {"workers", "BRAKkLJBRAKkLPTN", 0});
    run(path, {"fast", "F", 37});
    run(path, {"quick", "qQ", 38});
    run(path, {"abort", "!", SIGABRT, true});
    line(pie ? "[CPP20-NATIVE-TLS] PIE and resident DSO teardown passed\n"
             : "[CPP20-NATIVE-TLS] static TLS and process teardown passed\n");
    return 0;
}
