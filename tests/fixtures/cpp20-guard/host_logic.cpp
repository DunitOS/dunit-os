// Host witness for the *pinned upstream logic*, not target libc or native proof.
// Include the original LLVM 23.1.5 header, never edit the production build.
#define TESTING_CXA_GUARD
#include "cxa_guard_impl.h"

#include <pthread.h>
#include <signal.h>
#include <stdio.h>
#include <stdint.h>
#include <stdlib.h>
#include <sys/resource.h>
#include <sys/wait.h>
#include <unistd.h>

namespace {
void require(bool ok, const char *why)
{
    if (!ok) {
        fprintf(stderr, "[CPP-GUARD-HOST] FAIL: %s\n", why);
        _Exit(1);
    }
}

pthread_mutex_t observed_mutex = PTHREAD_MUTEX_INITIALIZER;
pthread_cond_t observed_cv = PTHREAD_COND_INITIALIZER;
unsigned waits = 0;
unsigned broadcasts = 0;
bool deny_wait = false;
thread_local uint32_t fake_tid = 0;
uint32_t thread_id() { return fake_tid; }

struct MockMutex {
    pthread_mutex_t mutex = PTHREAD_MUTEX_INITIALIZER;
    bool lock() { return pthread_mutex_lock(&mutex) != 0; }
    bool unlock() { return pthread_mutex_unlock(&mutex) != 0; }
} guard_mutex;

struct ObservedCond {
    pthread_cond_t cv = PTHREAD_COND_INITIALIZER;
    bool wait(MockMutex &guard_lock)
    {
        if (deny_wait) _Exit(42); // Recursion must abort, never enter wait.
        require(pthread_mutex_lock(&observed_mutex) == 0, "observer lock");
        ++waits; // Caller still owns the actual guard mutex at this point.
        require(pthread_cond_signal(&observed_cv) == 0, "observe pending wait");
        require(pthread_mutex_unlock(&observed_mutex) == 0, "observer unlock");
        // Main does not attempt release until the observation. It cannot
        // change pending state until this wait atomically drops guard_lock.
        require(pthread_cond_wait(&cv, &guard_lock.mutex) == 0, "observed guard wait");
        return false;
    }
    bool broadcast()
    {
        require(pthread_mutex_lock(&observed_mutex) == 0, "broadcast lock");
        ++broadcasts;
        require(pthread_mutex_unlock(&observed_mutex) == 0, "broadcast unlock");
        return pthread_cond_broadcast(&cv) != 0;
    }
} guard_cond;

using Init = __cxxabiv1::InitByteGlobalMutex<MockMutex, ObservedCond, guard_mutex, guard_cond, thread_id>;
using Guard = __cxxabiv1::GuardObject<Init>;

constexpr uint32_t value = 0x5971e3ac;
struct Trial {
    alignas(8) uint64_t guard;
    uint32_t contender_tid;
    uint32_t payload;
    uint32_t seen;
};

void *contend(void *arg)
{
    auto &trial = *static_cast<Trial *>(arg);
    fake_tid = trial.contender_tid;
    Guard guard(&trial.guard);
    require(guard.cxa_guard_acquire() == __cxxabiv1::INIT_IS_DONE, "contender must not initialize");
    trial.seen = trial.payload; // No observer lock publishes this write.
    return nullptr;
}

void actual_wait()
{
    Trial trial{0, 271, 0, 0};
    fake_tid = 113;
    Guard owner(&trial.guard);
    require(owner.cxa_guard_acquire() == __cxxabiv1::INIT_IS_PENDING, "owner acquired initial guard");
    pthread_t competitor;
    require(pthread_create(&competitor, nullptr, contend, &trial) == 0, "create competitor");
    require(pthread_mutex_lock(&observed_mutex) == 0, "report lock");
    while (waits == 0)
        require(pthread_cond_wait(&observed_cv, &observed_mutex) == 0, "wait for observed pending wait");
    require(broadcasts == 0, "completed before permission");
    require(pthread_mutex_unlock(&observed_mutex) == 0, "report unlock");
    trial.payload = value;
    owner.cxa_guard_release();
    require(pthread_join(competitor, nullptr) == 0 && trial.seen == value,
            "join contender and read exact guard-published payload");
    require(broadcasts == 1 && owner.cxa_guard_acquire() == __cxxabiv1::INIT_IS_DONE,
            "single broadcast and final completion");
    puts("[CPP-GUARD-HOST] pending-wait observed distinct=113,271 broadcast=1 payload=5971e3ac");
}

void expect_abort(bool alias)
{
    const pid_t child = fork(); // After positive worker was joined.
    require(child >= 0, "fork isolated host negative");
    if (child == 0) {
        alarm(5);
        deny_wait = true;
        constexpr uint32_t aliased_enosys = UINT32_MAX;
        Trial trial{0, aliased_enosys, 0, 0};
        fake_tid = alias ? aliased_enosys : 113;
        Guard owner(&trial.guard);
        require(owner.cxa_guard_acquire() == __cxxabiv1::INIT_IS_PENDING, "negative initial guard");
        if (alias) {
            pthread_t competitor;
            require(pthread_create(&competitor, nullptr, contend, &trial) == 0, "create aliased competitor");
            (void)pthread_join(competitor, nullptr);
        } else {
            Guard reentered(&trial.guard);
            (void)reentered.cxa_guard_acquire();
        }
        _Exit(43); // Returned/released unexpectedly.
    }
    int status = 0;
    require(waitpid(child, &status, 0) == child && WIFSIGNALED(status) && WTERMSIG(status) == SIGABRT,
            "isolated pthread algorithm negative must SIGABRT");
    puts(alias ? "[CPP-GUARD-HOST] captured -1 alias aborts across distinct threads"
               : "[CPP-GUARD-HOST] real same-thread reentry aborts before wait");
}
} // namespace

int main()
{
    const struct rlimit zero{0, 0};
    require(setrlimit(RLIMIT_CORE, &zero) == 0, "disable core files");
    alarm(15);
    actual_wait();
    expect_abort(false);
    expect_abort(true);
}
