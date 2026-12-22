#ifndef DUNIT_CPP20_CXXABI_SHARED_FIXTURE_H
#define DUNIT_CPP20_CXXABI_SHARED_FIXTURE_H

struct BridgeError {
    explicit BridgeError(int code) : value(code) {}
    virtual ~BridgeError();
    int value;
};

struct ActualError final : BridgeError {
    using BridgeError::BridgeError;
    ~ActualError() override;
};

struct ExceptionTrace {
    int executable_cleanup;
    int bridge_cleanup;
    int bridge_caught;
};

using ThrowCallback = void (*)(ExceptionTrace *, int);
extern "C" void bridge_dispatch(ThrowCallback callback, ExceptionTrace *trace, int value);

#endif
