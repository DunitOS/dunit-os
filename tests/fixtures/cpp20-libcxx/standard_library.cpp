#include <algorithm>
#include <charconv>
#include <cstdio>
#include <numeric>
#include <string>
#include <string_view>
#include <vector>

#if __cplusplus != 202002L || !defined(_LIBCPP_VERSION) || defined(__linux__)
#error Expected native Dunit C++20 with LLVM libc++
#endif

template <typename Number>
bool parse(std::string_view text, Number &value)
{
    const char *end = text.data() + text.size();
    const auto result = std::from_chars(text.data(), end, value);
    return result.ec == std::errc{} && result.ptr == end;
}

int main(int argc, char **argv)
{
    int input{};
    double fraction{};
    if (argc != 3 || !parse(argv[1], input) || !parse(argv[2], fraction)
            || input != 37 || fraction != 0.125) {
        std::puts("[CPP20-LIBCXX] FAIL numeric conversion");
        return 1;
    }

    std::vector<int> samples{input, 7, input + 8, 11};
    std::ranges::sort(samples);
    const auto sum = std::accumulate(samples.begin(), samples.end(), 0);

    // Keep an out-of-line libc++ conversion and force the string over SBO.
    std::string report("samples=");
    for (const int sample : samples) {
        if (report.back() != '=')
            report += ',';
        report += std::to_string(sample);
    }
    report += " sum=" + std::to_string(sum);
    report += " fraction=" + std::to_string(static_cast<int>(fraction * 1000));
    if (report != "samples=7,11,37,45 sum=100 fraction=125") {
        std::puts("[CPP20-LIBCXX] FAIL vector/string/algorithm result");
        return 2;
    }

    std::printf("[CPP20-LIBCXX] static standard library passed\n%s\n", report.c_str());
    return 0;
}
