#include "bridge.hpp"
#include "native_clock.h"

#include <chrono>
#if DUNIT_WORKLOAD_FILESYSTEM
#include <cstdio>
#include <cstring>
#include <filesystem>
#include <string_view>
#include <system_error>
#include <unistd.h>
#endif

using namespace std::chrono;
using namespace std::chrono_literals;

namespace {
template <class Clock> bool bracket(int monotonic)
{
    native_sample before{}, after{};
    if (!workload_c_clock(monotonic, &before))
        return false;
    const auto now = Clock::now().time_since_epoch();
    if (!workload_c_clock(monotonic, &after))
        return false;
    const auto ticks = [](native_sample value) {
        using Duration = typename Clock::duration;
        return duration_cast<Duration>(seconds(value.seconds)) +
               duration_cast<Duration>(nanoseconds(value.nanos));
    };
    return ticks(before) <= now && now <= ticks(after);
}

#if DUNIT_WORKLOAD_FILESYSTEM
namespace fs = std::filesystem;
constexpr std::string_view records[] = {"first Dunit worker\n", "second Dunit worker\n"};
constexpr const char *names[] = {"worker-a", "worker-b"};

fs::path record_path(const Workload &state, unsigned slot, const char *suffix)
{
    return fs::path(state.root) / (std::string(names[slot]) + suffix);
}

bool write_record(const Workload &state, unsigned slot)
{
    const auto pending = record_path(state, slot, ".pending");
    const auto final = record_path(state, slot, ".done");
    const auto record = records[slot];
    auto *file = std::fopen(pending.c_str(), "wb");
    if (!file)
        return false;
    const auto count = std::fwrite(record.data(), 1, record.size(), file);
    const int close = std::fclose(file);
    if (count != record.size() || close != 0)
        return false;
    std::error_code error;
    fs::rename(pending, final, error);
    return !error && fs::file_size(final, error) == record.size() && !error;
}

bool read_record(const fs::path &path, unsigned slot)
{
    const auto record = records[slot];
    auto *file = std::fopen(path.c_str(), "rb");
    if (!file)
        return false;
    char data[64]{};
    const auto count = std::fread(data, 1, sizeof(data), file);
    const bool good = !std::ferror(file);
    const int close = std::fclose(file);
    return good && close == 0 && count == record.size() &&
           std::memcmp(data, record.data(), count) == 0;
}
#endif
}

bool workload_clocks()
{
    static_assert(steady_clock::is_steady && !system_clock::is_steady);
    return bracket<steady_clock>(1) && bracket<system_clock>(0);
}

void workload_worker(Workload *state, unsigned slot)
{
    if (slot > 1)
        return;
    auto &s = *state;
    const unsigned bit = 1u << slot;
    auto &report = s.reports[slot];
    {
        std::unique_lock lock(s.lock);
        s.arrived |= bit;
        s.phase.notify_all();
        report.cv = s.phase.wait_for(lock, 8s, [&] { return s.admitted; }) &&
                    s.cv_payload == 73 && std::this_thread::get_id() != s.coordinator;
        s.waiting |= bit;
    }
    s.phase.notify_all();
    s.gate.wait(0, std::memory_order_acquire);
    report.atomic = s.gate.load(std::memory_order_acquire) == 1 && s.atomic_payload == 119;
    report.clocks = workload_clocks();
#if DUNIT_WORKLOAD_FILESYSTEM
    report.record = report.cv && report.atomic && write_record(s, slot);
#endif
    {
        std::lock_guard lock(s.lock);
        s.returned |= bit;
    }
    s.phase.notify_all();
}

void workload_start_bridge_thread(Workload *state, std::thread *thread)
{
    *thread = std::thread(workload_worker, state, 0u);
}

#if DUNIT_WORKLOAD_FILESYSTEM
bool workload_prepare_records(Workload *state)
{
    auto &s = *state;
    s.root = (fs::path("/tmp") /
             ("dunit-cxx-workload-" + std::to_string(static_cast<long>(::getpid())))).string();
    std::error_code error;
    // Never use or remove a preexisting prefix, even if it is empty.
    s.owns_root = fs::create_directory(s.root, error) && !error;
    return s.owns_root;
}

bool workload_finish_records(Workload *state, bool verify)
{
    auto &s = *state;
    if (!s.owns_root)
        return false;
    std::error_code error;
    unsigned seen = 0;
    bool entries_valid = true;
    if (verify) {
        for (fs::directory_iterator item(s.root, error), end; !error && item != end; item.increment(error)) {
            const auto leaf = item->path().filename();
            const auto slot = leaf == "worker-a.done" ? 0u : (leaf == "worker-b.done" ? 1u : 2u);
            if (slot == 2 || (seen & (1u << slot)) != 0 ||
                    !item->is_regular_file(error) || error || !read_record(item->path(), slot)) {
                entries_valid = false;
                break;
            }
            seen |= 1u << slot;
        }
    }
    bool ok = (!verify || (entries_valid && seen == 3)) && !error;
    for (unsigned slot = 0; slot < 2; ++slot) {
        for (const auto *suffix : {".pending", ".done"}) {
            fs::remove(record_path(s, slot, suffix), error);
            ok = ok && !error;
        }
    }
    const bool removed = fs::remove(s.root, error);
    ok = removed && !error && ok;
    s.owns_root = !removed;
    return ok;
}
#endif
