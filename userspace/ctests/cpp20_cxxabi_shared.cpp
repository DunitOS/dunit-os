#include "cpp20_cxxabi_shared_fixture.h"

#include <unistd.h>

namespace {
volatile int token = 47;

struct ExecutableCleanup {
    ExceptionTrace *trace;
    ~ExecutableCleanup() { ++trace->executable_cleanup; }
};

[[gnu::noinline]] void raise_error(ExceptionTrace *trace, int value) {
    ExecutableCleanup cleanup{trace};
    throw ActualError{value};
}
}

int main() {
    ExceptionTrace trace{};
    const int value = token;
    try {
        bridge_dispatch(raise_error, &trace, value);
    } catch (const BridgeError &error) {
        const auto *actual = dynamic_cast<const ActualError *>(&error);
        if (!actual || actual->value != value || trace.executable_cleanup != 1
                || trace.bridge_cleanup != 1 || trace.bridge_caught != 1)
            return 5;
        static constexpr char passed[] =
            "[CXXABI-DSO] PIE throw, DSO RTTI, cleanup and rethrow passed\n";
        return write(STDOUT_FILENO, passed, sizeof(passed) - 1) == sizeof(passed) - 1 ? 0 : 6;
    } catch (...) {
        return 7;
    }
    return 8;
}
