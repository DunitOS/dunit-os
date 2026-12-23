// Standalone native libc++abi guard regression; never installed by default.
#include <dunit/syscall.h>
#include <pthread.h>
#include <signal.h>
#include <spawn.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

extern "C" int __cxa_guard_acquire(uint64_t *);
extern "C" void __cxa_guard_release(uint64_t *);

#if !defined(DUNIT_NATIVE_GUARD_PIE) || (DUNIT_NATIVE_GUARD_PIE != 0 && DUNIT_NATIVE_GUARD_PIE != 1)
#error "Set DUNIT_NATIVE_GUARD_PIE to 0 for ET_EXEC or 1 for the PIE/DSO endpoint"
#endif

namespace {
#if DUNIT_NATIVE_GUARD_PIE
constexpr char mode[] = "pie";
char app[] = "/app/cpp20_guard_pie";
#else
constexpr char mode[] = "static";
char app[] = "/app/cpp20_guard_static";
#endif
constexpr uint32_t expected = 0x5971e3ac;
static_assert(SIGABRT == 6, "native SIGABRT marker");
char recurse_arg[] = "--reenter";

void require(bool ok, const char *why)
{
    if (!ok) {
        char evidence[160];
        const int length = snprintf(evidence, sizeof(evidence), "[CPP-GUARD] FAIL mode=%s %s\n", mode, why);
        if (length > 0 && static_cast<size_t>(length) < sizeof(evidence))
            (void)write(STDERR_FILENO, evidence, static_cast<size_t>(length));
        _Exit(1);
    }
}

template <size_t N>
void emit(const char (&evidence)[N], int length, const char *why)
{
    // One complete native write preserves the kernel's single STDOUT record.
    require(length > 0 && static_cast<size_t>(length) < N &&
            write(STDOUT_FILENO, evidence, static_cast<size_t>(length)) == static_cast<ssize_t>(length), why);
}

pid_t exact_tid()
{
    const pid_t public_id = gettid();
    // The pinned x86_64 musl wrapper reads six long syscall_arg_t varargs,
    // even for this existing zero-argument native query.
    require(public_id > 0 && syscall(SYS_GET_TID, 0L, 0L, 0L, 0L, 0L, 0L) == public_id,
            "public/native thread identity");
    return public_id;
}

struct Trial {
    alignas(8) uint64_t guard;
    pthread_mutex_t mutex;
    pthread_cond_t cv;
    pid_t owner_tid;
    pid_t contender_tid;
    bool pending;
    bool attempted;
    bool release;
    unsigned initialized;
    unsigned done;
    uint32_t payload;
    uint32_t seen_owner;
    uint32_t seen_contender;
};

void lock(Trial &t) { require(pthread_mutex_lock(&t.mutex) == 0, "test lock"); }
void unlock(Trial &t) { require(pthread_mutex_unlock(&t.mutex) == 0, "test unlock"); }
void notify(Trial &t) { require(pthread_cond_broadcast(&t.cv) == 0, "test notify"); }
void wait(Trial &t) { require(pthread_cond_wait(&t.cv, &t.mutex) == 0, "test wait"); }

void *owner(void *opaque)
{
    auto &t = *static_cast<Trial *>(opaque);
    const pid_t tid = exact_tid();
    require(__cxa_guard_acquire(&t.guard) == 1, "owner failed to acquire fresh guard");
    lock(t);
    t.owner_tid = tid;
    t.pending = true;
    ++t.initialized;
    notify(t);
    while (!t.release)
        wait(t);
    unlock(t);
    t.payload = expected;
    __cxa_guard_release(&t.guard);
    lock(t);
    t.seen_owner = t.payload;
    ++t.done;
    unlock(t);
    return nullptr;
}

void *contender(void *opaque)
{
    auto &t = *static_cast<Trial *>(opaque);
    const pid_t tid = exact_tid();
    lock(t);
    while (!t.pending)
        wait(t);
    t.contender_tid = tid;
    t.attempted = true;
    notify(t);
    unlock(t);
    // No test mutex protects the read: the *real guard* must publish payload.
    require(__cxa_guard_acquire(&t.guard) == 0, "contender tried to initialize twice");
    const uint32_t seen = t.payload;
    lock(t);
    t.seen_contender = seen;
    ++t.done;
    unlock(t);
    return nullptr;
}

void positive(pid_t parent, pid_t parent_tid)
{
    Trial t{};
    require(pthread_mutex_init(&t.mutex, nullptr) == 0 && pthread_cond_init(&t.cv, nullptr) == 0,
            "test gate init");
    pthread_t owner_thread, contender_thread;
    require(pthread_create(&owner_thread, nullptr, owner, &t) == 0, "owner pthread_create");
    require(pthread_create(&contender_thread, nullptr, contender, &t) == 0, "contender pthread_create");
    lock(t);
    while (!t.attempted)
        wait(t);
    require(t.pending && t.initialized == 1 && t.done == 0 &&
            t.owner_tid > 0 && t.contender_tid > 0 &&
            t.owner_tid != t.contender_tid && t.owner_tid != parent_tid && t.contender_tid != parent_tid,
            "two distinct live worker IDs while owner pending");
    // This rendezvous witnesses the approach to acquire, not internal wait.
    t.release = true;
    notify(t);
    unlock(t);
    require(pthread_join(owner_thread, nullptr) == 0 && pthread_join(contender_thread, nullptr) == 0,
            "join both workers");
    require(t.initialized == 1 && t.done == 2 && t.seen_owner == expected &&
            t.seen_contender == expected && __cxa_guard_acquire(&t.guard) == 0,
            "exact published payload or final guard state");
    require(pthread_cond_destroy(&t.cv) == 0 && pthread_mutex_destroy(&t.mutex) == 0, "test gate cleanup");
    char evidence[160];
    const int length = snprintf(evidence, sizeof(evidence),
                                "[CPP-GUARD] positive mode=%s parent=%d main_tid=%d owner=%d contender=%d "
                                "init=1 readers=2 payload=%08x\n",
                                mode, parent, parent_tid, t.owner_tid, t.contender_tid, static_cast<unsigned>(expected));
    emit(evidence, length, "positive output");
}

int reenter(const char *parent_arg)
{
    char *end = nullptr;
    const long parent = strtol(parent_arg, &end, 10);
    const pid_t child = getpid(), tid = exact_tid();
    require(end != parent_arg && *end == '\0' && parent > 0 && parent <= INT32_MAX &&
            child > 0 && child != parent, "isolated recursion identity");
    alignas(8) uint64_t guard = 0;
    require(__cxa_guard_acquire(&guard) == 1, "reentry did not acquire fresh guard");
    char evidence[128];
    const int length = snprintf(evidence, sizeof(evidence),
                                "[CPP-GUARD] armed mode=%s parent=%ld child=%d tid=%d\n", mode, parent, child, tid);
    emit(evidence, length, "armed output");
    // Intentional direct ABI reentry on the same thread, not C++ source-level UB.
    (void)__cxa_guard_acquire(&guard);
    require(false, "real same-thread recursive acquisition returned");
    return 1;
}
} // namespace

int main(int argc, char **argv)
{
    if (argc == 3 && strcmp(argv[1], recurse_arg) == 0)
        return reenter(argv[2]);
    require(argc == 1, "unexpected args");
    const pid_t parent = getpid(), tid = exact_tid();
    require(parent > 0, "main pid");
    positive(parent, tid);
    char parent_arg[16];
    const int count = snprintf(parent_arg, sizeof(parent_arg), "%d", parent);
    require(count > 0 && static_cast<size_t>(count) < sizeof(parent_arg), "encode parent pid");
    char *args[] = {app, recurse_arg, parent_arg, nullptr};
    char *environment[] = {nullptr};
    pid_t child = 0;
    require(posix_spawn(&child, app, nullptr, nullptr, args, environment) == 0 && child > 0 && child != parent,
            "spawn isolated recursion child");
    int status = 0;
    require(waitpid(child, &status, 0) == child && WIFSIGNALED(status) && WTERMSIG(status) == SIGABRT,
            "native SIGABRT wait status");
    char evidence[128];
    const int length = snprintf(evidence, sizeof(evidence),
                                "[CPP-GUARD] passed mode=%s parent=%d child=%d posix_sig=6\n", mode, parent, child);
    emit(evidence, length, "pass output");
    return 0;
}
