#ifndef DUNIT_CPP20_WORKLOAD_BRIDGE_HPP
#define DUNIT_CPP20_WORKLOAD_BRIDGE_HPP

#include <atomic>
#include <condition_variable>
#include <mutex>
#include <string>
#include <thread>

#if !DUNIT_WORKLOAD_HOST_CONTROL
#if __cplusplus != 202002L || !defined(_LIBCPP_VERSION) || defined(__linux__)
#error Expected pinned native Dunit C++20 libc++
#endif
#if !_LIBCPP_HAS_THREADS || !_LIBCPP_HAS_THREAD_API_PTHREAD
#error Expected the native libc++ pthread profile
#endif
#if DUNIT_WORKLOAD_FILESYSTEM && !_LIBCPP_HAS_FILESYSTEM
#error This fixture variant requires an explicit filesystem-enabled native libc++ package
#endif
#endif

struct WorkerResult {
    bool cv{};
    bool atomic{};
    bool clocks{};
    bool record{};
};

struct Workload {
    std::mutex lock;
    std::condition_variable phase;
    unsigned arrived{};
    unsigned waiting{};
    unsigned returned{};
    bool admitted{};
    int cv_payload{};
    std::atomic<unsigned> gate{0};
    int atomic_payload{};
    std::thread::id coordinator{std::this_thread::get_id()};
    WorkerResult reports[2]{};
#if DUNIT_WORKLOAD_FILESYSTEM
    std::string root;
    bool owns_root{};
#endif
};

// A fixture-internal cross-TU interface, not a new SDK or C ABI contract.
extern "C" void workload_start_bridge_thread(Workload *state, std::thread *thread);
extern "C" void workload_worker(Workload *state, unsigned slot);
extern "C" bool workload_clocks();
#if DUNIT_WORKLOAD_FILESYSTEM
extern "C" bool workload_prepare_records(Workload *state);
extern "C" bool workload_finish_records(Workload *state, bool verify);
#endif

#endif
