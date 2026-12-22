#include <algorithm>
#include <charconv>
#include <cstring>
#include <string>
#include <unistd.h>
#include <vector>

namespace {
struct Parsed {
    int value;
};

struct Scope {
    int *cleaned;
    ~Scope() { ++*cleaned; }
};

[[gnu::noinline]] void deliver(int value, int *cleaned) {
    Scope scope{cleaned};
    throw Parsed{value};
}

using wide = unsigned __int128;
volatile wide numerator = (wide{1} << 76) + 71;
constexpr wide expected = (wide{0x6e} << 64) | 0xb3e45306eb3e4532ULL;

int exercise(const char *integer, const char *fraction) {
    int value{};
    double ratio{};
    const auto *const integer_end = integer + std::strlen(integer);
    const auto *const fraction_end = fraction + std::strlen(fraction);
    const auto parsed_int = std::from_chars(integer, integer_end, value);
    const auto parsed_fraction = std::from_chars(fraction, fraction_end, ratio);
    if (parsed_int.ec != std::errc{} || parsed_int.ptr != integer_end || value != 37
            || parsed_fraction.ec != std::errc{} || parsed_fraction.ptr != fraction_end || ratio != 0.125)
        return 2;

    char rendered[16]{};
    const auto converted = std::to_chars(rendered, rendered + sizeof(rendered), ratio,
                                         std::chars_format::fixed, 3);
    if (converted.ec != std::errc{} || std::string(rendered, converted.ptr) != "0.125")
        return 3;
    std::vector<std::string> values{std::string(56, 'z'), std::string(56, 'a'), std::string(56, 'm')};
    std::ranges::sort(values);
    if (values.front() != std::string(56, 'a') || values.back() != std::string(56, 'z'))
        return 4;

    volatile unsigned divisor = static_cast<unsigned>(value);
    const wide loaded = numerator;
    if (loaded / divisor != expected || loaded % divisor != 13)
        return 5;

    int cleaned = 0;
    try {
        deliver(value, &cleaned);
    } catch (const Parsed &parsed) {
        return parsed.value == value && cleaned == 1 ? 0 : 6;
    }
    return 7;
}
}

int main(int argc, char **argv) {
    if (argc != 3)
        return 1;
    const int code = exercise(argv[1], argv[2]);
    if (code != 0)
        return code;
    static constexpr char passed[] =
        "[SDK-RUNTIME] static STL, compiler helpers and unwind cleanup passed\n";
    return write(STDOUT_FILENO, passed, sizeof(passed) - 1) == sizeof(passed) - 1 ? 0 : 8;
}
