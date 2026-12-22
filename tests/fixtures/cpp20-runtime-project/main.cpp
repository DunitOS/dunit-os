#include "bridge.h"
#include <unistd.h>

#ifndef RUNTIME_PROJECT_MODE
#error Missing fixture mode
#endif

int main(int argc, char **argv) {
    int value;
    double fraction;
    if (!read_arguments(argc, argv, &value, &fraction))
        return 1;
    unsigned cleanups = 0;
    try {
        (void)convert_and_throw(value, fraction, cleanups);
        return 2;
    } catch (const runtime_error &error) {
        if (error.code != 40 || cleanups != 1)
            return 3;
    } catch (...) {
        return 4;
    }
    constexpr char marker[] = "[CXX-RUNTIME-PROJECT] " RUNTIME_PROJECT_MODE " mixed C/C++ STL, throw and cleanup passed\n";
    return write(STDOUT_FILENO, marker, sizeof(marker) - 1) == sizeof(marker) - 1 ? 0 : 5;
}
