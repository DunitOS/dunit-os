#include <chrono>
#include <stdio.h>
#include <time.h>

using namespace std::chrono;

namespace {
template <class Duration>
Duration native_ticks(timespec ts)
{
    return duration_cast<Duration>(seconds{ts.tv_sec}) + duration_cast<Duration>(nanoseconds{ts.tv_nsec});
}

template <class Clock>
bool bracket_clock(clockid_t id, typename Clock::time_point &now)
{
    timespec before{}, after{};
    if (clock_gettime(id, &before) != 0)
        return false;
    now = Clock::now();
    if (clock_gettime(id, &after) != 0)
        return false;

    using duration = typename Clock::duration;
    return native_ticks<duration>(before) <= now.time_since_epoch() &&
           now.time_since_epoch() <= native_ticks<duration>(after);
}

int fail(const char *stage)
{
    printf("[CPP20-CHRONO] FAIL %s\n", stage);
    return 1;
}

// Read inputs at runtime so only providing constexpr calendar support
// cannot make the native fixture pass without executing the checks.
volatile int leap_year = 2000;
volatile int common_year = 1900;
volatile time_t pre_epoch = -1;

bool calendar()
{
    const auto leap_day = year{leap_year} / February / 29;
    const auto bad_day = year{common_year} / February / 29;
    const auto following = sys_days{leap_day} + days{1};
    if (!leap_day.ok() || bad_day.ok() || weekday{sys_days{leap_day}} != Tuesday ||
        year_month_day{following} != year{2000} / March / 1)
        return false;

    const time_t stamp = pre_epoch;
    const auto instant = system_clock::from_time_t(stamp);
    const auto date = floor<days>(instant);
    return system_clock::to_time_t(instant) == stamp &&
           year_month_day{date} == year{1969} / December / 31 &&
           instant - date == hours{23} + minutes{59} + seconds{59};
}
}  // namespace

int main()
{
    static_assert(steady_clock::is_steady && !system_clock::is_steady);
    system_clock::time_point wall;
    steady_clock::time_point start, stop;
    if (!bracket_clock<system_clock>(CLOCK_REALTIME, wall))
        return fail("system_clock not in native CLOCK_REALTIME bracket");
    if (!bracket_clock<steady_clock>(CLOCK_MONOTONIC, start))
        return fail("steady_clock not in initial native CLOCK_MONOTONIC bracket");

    constexpr auto requested = milliseconds{20};
    const timespec delay{0, duration_cast<nanoseconds>(requested).count()};
    if (clock_nanosleep(CLOCK_MONOTONIC, 0, &delay, nullptr) != 0)
        return fail("native monotonic sleep");
    if (!bracket_clock<steady_clock>(CLOCK_MONOTONIC, stop) || stop - start < requested)
        return fail("steady_clock did not cover native sleep interval");
    if (!bracket_clock<system_clock>(CLOCK_REALTIME, wall))
        return fail("system_clock not in final native CLOCK_REALTIME bracket");
    puts("[CPP20-CHRONO] both clocks match POSIX; monotonic sleep passed");

    if (!calendar())
        return fail("Gregorian leap day or pre-epoch conversion");
    puts("[CPP20-CHRONO] leap day and negative Unix time passed");
    return 0;
}
