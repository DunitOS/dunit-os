#include "bridge.h"

#include <unistd.h>

namespace {
int exercise_stl(const char *integer, const char *fraction) {
    std::vector<std::string> cells{
        std::string(56, 'z'), std::string(56, 'a'), std::string(56, 'm'),
    };
    const auto original_capacity = cells.capacity();
    std::string description;
    const int code = transform_cells(&cells, &description, integer, fraction);
    if (code != 0)
        return code;

    // Storage allocated and sorted in the DSO is read and destroyed in the PIE.
    if (cells.size() != 4 || cells.capacity() <= original_capacity
            || cells[0] != std::string(56, 'a') || cells[1] != std::string(56, 'h')
            || cells[2] != std::string(56, 'm') || cells[3] != std::string(56, 'z')
            || description != std::string(56, 'x') + ":0.125")
        return 4;
    return 0;
}
}

int main(int argc, char **argv) {
    if (argc != 3)
        return 1;
    const int code = exercise_stl(argv[1], argv[2]);
    if (code != 0)
        return code;
    static constexpr char passed[] =
        "[LIBCXX-DSO] shared vector, strings, sorting and charconv passed\n";
    return write(STDOUT_FILENO, passed, sizeof(passed) - 1) == sizeof(passed) - 1 ? 0 : 5;
}
