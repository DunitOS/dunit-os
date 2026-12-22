#include "bridge.h"

#include <algorithm>
#include <charconv>
#include <cstring>

int transform_cells(std::vector<std::string> *cells, std::string *description,
                    const char *integer, const char *fraction) {
    int value{};
    double ratio{};
    const auto *const integer_end = integer + std::strlen(integer);
    const auto *const fraction_end = fraction + std::strlen(fraction);
    const auto from_int = std::from_chars(integer, integer_end, value);
    const auto from_float = std::from_chars(fraction, fraction_end, ratio);
    if (from_int.ec != std::errc{} || from_int.ptr != integer_end || value < 10 || value > 99
            || from_float.ec != std::errc{} || from_float.ptr != fraction_end
            || !(ratio > 0.0 && ratio < 1.0))
        return 2;

    char encoded[16]{};
    const auto to_float = std::to_chars(encoded, encoded + sizeof(encoded), ratio,
                                       std::chars_format::fixed, 3);
    if (to_float.ec != std::errc{})
        return 3;
    cells->reserve(cells->capacity() + 1);
    cells->emplace_back(56, static_cast<char>('a' + value % 10));
    std::ranges::sort(*cells);
    description->assign(56, 'x');
    description->append(":");
    description->append(encoded, to_float.ptr);
    return 0;
}
