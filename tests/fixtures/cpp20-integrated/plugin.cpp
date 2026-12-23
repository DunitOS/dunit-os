#include "bridge.hpp"
#include "fixture.h"

#include <atomic>
#include <exception>
#include <new>
#include <stdexcept>
#include <string_view>

using namespace std::chrono;
using namespace std::chrono_literals;
using namespace integrated;

namespace {
struct Lifetime {
    Lifetime() { trace('C'); }
    ~Lifetime() { trace(complete ? 'D' : '?'); }
    bool complete{};
};

// A real C++ ctor/dtor using the pinned process-wide atexit implementation.
// This neither requires a new SDK driver flag nor claims ELF dlclose-unload.
alignas(Lifetime) unsigned char storage[sizeof(Lifetime)];
Lifetime *lifetime;

void destroy()
{
    lifetime->~Lifetime();
}

void construct()
{
    if (lifetime)
        std::_Exit(96);
    lifetime = ::new (static_cast<void *>(storage)) Lifetime;
    if (std::atexit(destroy) != 0)
        std::_Exit(96);
}

#if INTEGRATED_DYNAMIC
[[gnu::constructor]] void loaded() { construct(); }
#endif

struct UnwindTrace {
    char tag;
    ~UnwindTrace() { trace(tag); }
};

struct TlsTrace {
    std::atomic<unsigned> *retired;
    ~TlsTrace() {
        retired->fetch_add(1, std::memory_order_relaxed);
        trace('T');
    }
};

[[clang::noinline]] void plugin_probe(bool reverse, ThrowFromApp from_app)
{
    if (!reverse) {
        const UnwindTrace guard{'U'};
        throw std::runtime_error(forward_message);
    }
    try {
        const UnwindTrace guard{'V'};
        from_app();
    } catch (const std::exception &error) {
        if (dynamic_cast<const std::logic_error *>(&error) != nullptr &&
            dynamic_cast<const std::runtime_error *>(&error) == nullptr &&
            error.what() == std::string_view(reverse_message))
            trace('R');
        throw;
    }
}
} // namespace

extern "C" bool dunit_integrated_run(AppWorker exercise)
{
#if !INTEGRATED_DYNAMIC
    construct(); // The static parent must not run the child's constructor.
#endif
    if (!lifetime || !exercise || !workload_clocks())
        return false;
    Workload state;
    if (!workload_prepare_records(&state))
        return false;

    std::atomic<unsigned> retired{0};
    bool exception_round_trip = false;
    std::thread first;
    workload_start_bridge_thread(&state, &first);
    std::thread second([&] {
        thread_local TlsTrace tls{&retired};
        // Observe real worker lifetime, not a local object destroyed on return.
        if (tls.retired != &retired || retired.load(std::memory_order_relaxed) != 0)
            std::_Exit(95);
        workload_worker(&state, 1);
        exception_round_trip = exercise(plugin_probe);
        if (retired.load(std::memory_order_relaxed) != 0)
            std::_Exit(95);
    });
    bool good = first.get_id() != second.get_id();
    {
        std::unique_lock lock(state.lock);
        const bool arrived = state.phase.wait_for(lock, 8s, [&] { return state.arrived == 3; });
        good = good && arrived;
        state.cv_payload = 73;
        state.admitted = true;
    }
    state.phase.notify_all();
    {
        std::unique_lock lock(state.lock);
        const bool waiting = state.phase.wait_for(lock, 8s, [&] { return state.waiting == 3; });
        good = good && waiting;
        const auto start = steady_clock::now();
        state.gate.notify_all(); // Unchanged value is not a release.
        const bool early = state.phase.wait_for(lock, 30ms, [&] { return state.returned != 0; });
        good = good && !early && steady_clock::now() - start >= 20ms;
    }
    state.atomic_payload = 119;
    state.gate.store(1, std::memory_order_release);
    state.gate.notify_all();
    first.join();
    second.join();

    good = good && state.returned == 3 && workload_clocks() && exception_round_trip &&
           retired.load(std::memory_order_relaxed) == 1;
    for (const auto &report : state.reports)
        good = good && report.cv && report.atomic && report.clocks && report.record;
    const bool cleaned = workload_finish_records(&state, good);
    if (!good || !cleaned)
        return false;
    trace('J'); // The TLS destructor and filesystem cleanup must precede this.
    lifetime->complete = true;
    return true;
}
