#pragma once

#include <algorithm>
#include <array>
#include <charconv>
#include <optional>
#include <string>
#include <string_view>
#include <vector>

namespace runtime_posix {
using Nonce = std::array<unsigned char, 16>;
constexpr size_t max_frame = 64;
constexpr std::string_view numbers = "2.25,1.5,3.75,2";
constexpr std::string_view expected = "6,8,9,15";

inline std::string request(const Nonce &nonce)
{
    std::string bytes(reinterpret_cast<const char *>(nonce.data()), nonce.size());
    bytes.append(numbers);
    return bytes;
}

inline std::optional<std::string> sorted_reply(std::string_view frame)
{
    if (frame.size() <= Nonce{}.size() || frame.size() > max_frame)
        return std::nullopt;

    constexpr size_t field_count = 4;
    std::vector<int> quarters;
    auto fields = frame.substr(Nonce{}.size());
    const char *current = fields.data();
    const char *end = current + fields.size();
    for (size_t i = 0; i < field_count; ++i) {
        double value{};
        const auto [next, error] = std::from_chars(current, end, value, std::chars_format::fixed);
        if (error != std::errc{} || !(value >= 0.0 && value <= 25.0))
            return std::nullopt;
        const double scaled = value * 4.0;
        const auto integer = static_cast<int>(scaled);
        if (scaled != integer)
            return std::nullopt;
        quarters.push_back(integer);
        if (i + 1 == field_count) {
            if (next != end)
                return std::nullopt;
        } else {
            if (next == end || *next != ',')
                return std::nullopt;
            current = next + 1;
        }
    }

    std::sort(quarters.begin(), quarters.end());
    std::string reply(frame.substr(0, Nonce{}.size()));
    for (size_t i = 0; i < quarters.size(); ++i) {
        if (i != 0)
            reply.push_back(',');
        char digits[4];
        const auto [last, error] = std::to_chars(digits, digits + sizeof(digits), quarters[i]);
        if (error != std::errc{})
            return std::nullopt;
        reply.append(digits, last);
    }
    return reply;
}

inline bool valid_reply(std::string_view reply, const Nonce &nonce)
{
    const std::string_view correlation(reinterpret_cast<const char *>(nonce.data()), nonce.size());
    return reply.size() == correlation.size() + expected.size() &&
           reply.substr(0, correlation.size()) == correlation && reply.substr(correlation.size()) == expected;
}
}  // namespace runtime_posix
