#include "bridge.h"
#include <algorithm>
#include <charconv>
#include <vector>

struct unwind_guard {
    unsigned &cleanups;
    ~unwind_guard() { ++cleanups; }
};

std::string convert_and_throw(int value, double fraction, unsigned &cleanups) {
    unwind_guard guard{cleanups};
    char formatted[32];
    const auto result = std::to_chars(formatted, formatted + sizeof(formatted), fraction);
    if (result.ec != std::errc{})
        return {};
    std::vector<std::string> strings{
        "zzz runtime project bridge", "aaa runtime project bridge",
        std::string(formatted, result.ptr).append(" bbb runtime project bridge")
    };
    std::ranges::sort(strings);
    if (strings.size() != 3 || strings[0] != "0.125 bbb runtime project bridge"
        || strings[2] != "zzz runtime project bridge")
        return {};
    throw runtime_error{value + static_cast<int>(strings.size())};
}
