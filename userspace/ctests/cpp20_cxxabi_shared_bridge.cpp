#include "cpp20_cxxabi_shared_fixture.h"

#include <unistd.h>

// Keep the key functions, and thus the canonical RTTI, in the loaded DSO.
BridgeError::~BridgeError() = default;
ActualError::~ActualError() = default;

namespace {
struct BridgeCleanup {
    ExceptionTrace *trace;
    ~BridgeCleanup() { ++trace->bridge_cleanup; }
};
}

void bridge_dispatch(ThrowCallback callback, ExceptionTrace *trace, int value) {
    BridgeCleanup cleanup{trace};
    try {
        callback(trace, value);
    } catch (const BridgeError &error) {
        const auto *actual = dynamic_cast<const ActualError *>(&error);
        if (!actual || actual->value != value || trace->executable_cleanup != 1
                || trace->bridge_cleanup != 0 || trace->bridge_caught != 0)
            _exit(2);
        ++trace->bridge_caught;
        throw;
    } catch (...) {
        _exit(3);
    }
    _exit(4);
}
