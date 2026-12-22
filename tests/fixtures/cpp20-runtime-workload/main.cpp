#include "bridge.hpp"

#include <chrono>
#include <cstddef>
#include <cstdio>
#include <unistd.h>

using namespace std::chrono;
using namespace std::chrono_literals;

static int fail(const char *phase)
{
    std::printf("[CPP20-RUNTIME-WORKLOAD] FAIL %s mode=%s\n", phase, DUNIT_WORKLOAD_MODE);
    return 1;
}

// The native terminal serializes each stdout write as a separate record.
template <std::size_t N>
static bool report_success(const char (&line)[N])
{
    return ::write(STDOUT_FILENO, line, N - 1) == static_cast<ssize_t>(N - 1);
}

int main()
{
    Workload state;
    if (!workload_clocks())
        return fail("bridge standard clocks outside native C brackets");
#if DUNIT_WORKLOAD_FILESYSTEM
    if (!workload_prepare_records(&state))
        return fail("exclusive disposable record directory");
#endif

    std::thread first;
    workload_start_bridge_thread(&state, &first);
    std::thread second([&] { workload_worker(&state, 1u); });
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
        // A notification of an unchanged atomic gate is not a release.
        state.gate.notify_all();
        const auto start = steady_clock::now();
        const bool early = state.phase.wait_for(lock, 30ms, [&] { return state.returned != 0; });
        good = good && !early && steady_clock::now() - start >= 20ms;
    }
    state.atomic_payload = 119;
    state.gate.store(1, std::memory_order_release);
    state.gate.notify_all();
    first.join();
    second.join();

    good = good && state.returned == 3 && workload_clocks();
    for (const auto &report : state.reports) {
        good = good && report.cv && report.atomic && report.clocks;
#if DUNIT_WORKLOAD_FILESYSTEM
        good = good && report.record;
#endif
    }
#if DUNIT_WORKLOAD_FILESYSTEM
    const bool cleaned = workload_finish_records(&state, good);
    if (!cleaned)
        return fail("records, exact bytes or cleanup");
#endif
    if (!good)
        return fail("thread, condition variable, atomic handoff, clock or worker records");
    if (!report_success("[CPP20-RUNTIME-WORKLOAD] " DUNIT_WORKLOAD_MODE
                        " threads CV atomic and chrono passed\n"))
        return fail("write synchronization result");
#if DUNIT_WORKLOAD_FILESYSTEM
    if (!report_success("[CPP20-RUNTIME-WORKLOAD] " DUNIT_WORKLOAD_MODE
                        " filesystem records and cleanup passed\n"))
        return fail("write filesystem result");
#endif
    return 0;
}
