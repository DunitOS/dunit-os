#include <atomic>
#include <chrono>
#include <condition_variable>
#include <cstdint>
#include <cstdio>
#include <mutex>
#include <thread>

#if __cplusplus != 202002L || !defined(_LIBCPP_VERSION) || defined(__linux__)
#error Expected native Dunit C++20 with LLVM libc++
#endif
#if !_LIBCPP_HAS_THREADS || !_LIBCPP_HAS_THREAD_API_PTHREAD
#error Expected the native libc++ pthread profile
#endif

using namespace std::chrono_literals;

enum Failure : unsigned {
    identity = 1u << 0,
    tls = 1u << 1,
    cv_start = 1u << 2,
    cv_payload = 1u << 3,
    ready_timeout = 1u << 4,
    atomic_entry = 1u << 5,
    premature_return = 1u << 6,
    atomic_payload = 1u << 7,
    cleanup = 1u << 8,
    cv_timeout = 1u << 9,
};

struct Shared {
    std::mutex mutex;
    std::condition_variable cv;
    unsigned ready{};
    unsigned entering_wait{};
    unsigned returned{};
    bool start{};
    int cv_value{};
    std::atomic<unsigned> gate{0};
    int atomic_value{};
    std::atomic<unsigned> errors{0};
    std::uintptr_t slots[2]{};
};

static thread_local volatile unsigned thread_slot = 41;

void worker(Shared &shared, unsigned index, std::thread::id main_id)
{
    if (std::this_thread::get_id() == main_id)
        shared.errors.fetch_or(identity);
    if (thread_slot != 41)
        shared.errors.fetch_or(tls);
    thread_slot = 100 + index;
    shared.slots[index] = reinterpret_cast<std::uintptr_t>(&thread_slot);

    {
        std::unique_lock lock(shared.mutex);
        ++shared.ready;
        shared.cv.notify_all();
        if (!shared.cv.wait_for(lock, 8s, [&] { return shared.start; })) {
            shared.errors.fetch_or(cv_start);
            return;
        }
        if (shared.cv_value != 73)
            shared.errors.fetch_or(cv_payload);
        ++shared.entering_wait;
    }
    shared.cv.notify_all();
    shared.gate.wait(0, std::memory_order_acquire);
    // Inspect the payload only after seeing the releasing store.
    if (shared.gate.load(std::memory_order_acquire) != 1 || shared.atomic_value != 42)
        shared.errors.fetch_or(atomic_payload);
    if (thread_slot != 100 + index)
        shared.errors.fetch_or(tls);
    {
        std::lock_guard lock(shared.mutex);
        ++shared.returned;
    }
    shared.cv.notify_all();
}

int main()
{
    Shared shared;
    thread_slot = 99;
    const auto main_id = std::this_thread::get_id();
    std::thread first([&] { worker(shared, 0, main_id); });
    std::thread second([&] { worker(shared, 1, main_id); });
    if (first.get_id() == second.get_id())
        shared.errors.fetch_or(identity);
    {
        std::unique_lock lock(shared.mutex);
        if (!shared.cv.wait_for(lock, 8s, [&] { return shared.ready == 2; }))
            shared.errors.fetch_or(ready_timeout);
        shared.cv_value = 73;
        shared.start = true;
    }
    shared.cv.notify_all();
    {
        std::unique_lock lock(shared.mutex);
        if (!shared.cv.wait_for(lock, 8s, [&] { return shared.entering_wait == 2; }))
            shared.errors.fetch_or(atomic_entry);
        // Notifications alone must not release an atomic wait on the old value.
        shared.gate.notify_all();
        const auto started = std::chrono::steady_clock::now();
        if (shared.cv.wait_for(lock, 30ms, [&] { return shared.returned != 0; }))
            shared.errors.fetch_or(premature_return);
        else if (std::chrono::steady_clock::now() - started < 20ms)
            shared.errors.fetch_or(cv_timeout);
    }
    shared.atomic_value = 42;
    shared.gate.store(1, std::memory_order_release);
    shared.gate.notify_all();
    first.join();
    second.join();

    const auto main_slot = reinterpret_cast<std::uintptr_t>(&thread_slot);
    if (thread_slot != 99 || !shared.slots[0] || !shared.slots[1]
            || shared.slots[0] == shared.slots[1]
            || shared.slots[0] == main_slot || shared.slots[1] == main_slot)
        shared.errors.fetch_or(tls);
    if (shared.returned != 2)
        shared.errors.fetch_or(cleanup);
    if (const unsigned failures = shared.errors.load()) {
        std::printf("[CPP20-LIBCXX-THREADS] FAIL flags=%u\n", failures);
        return 1;
    }

    std::puts("[CPP20-LIBCXX-THREADS] two threads joined");
    std::puts("[CPP20-LIBCXX-THREADS] CV and atomic wait passed");
    std::puts("[CPP20-LIBCXX-THREADS] three isolated TLS slots passed");
    return 0;
}
