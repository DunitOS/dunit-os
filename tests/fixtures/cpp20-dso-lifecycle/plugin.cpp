#include "fixture.h"
#include <dlfcn.h>
#include <string.h>
#include <unwind.h>

namespace {
struct Lifetime {
    int calls;

    Lifetime() : calls(0) { emit_event('C'); }
    ~Lifetime() { emit_event(calls == 2 ? 'D' : '?'); }
} lifetime;

struct Base {
    virtual int value() const = 0;
};

struct Sample : Base {
    explicit Sample(int input) : input(input) {}
    ~Sample() { emit_event('r'); }

    int value() const override { return input * 3; }
    int input;
};

struct Other final : Base {
    int value() const override { return 0; }
};

[[clang::noinline]] int checked_value(const Base *object)
{
    const auto *sample = dynamic_cast<const Sample *>(object);
    return sample ? sample->value() : -1;
}

_Unwind_Reason_Code probe_frame(_Unwind_Context *context, void *argument)
{
    const auto pc = _Unwind_GetIP(context);
    Dl_info info{};
    if (pc && dladdr(reinterpret_cast<const void *>(pc - 1), &info) &&
        info.dli_fname && strcmp(info.dli_fname, plugin_path) == 0) {
        *static_cast<bool *>(argument) = true;
        return _URC_NORMAL_STOP;
    }
    return _URC_NO_REASON;
}
}  // namespace

extern "C" [[gnu::visibility("default")]] int dunit_cxx_lifecycle_exercise(int input)
{
    Sample sample(input);
    Other other;
    bool saw_plugin_frame = false;
    _Unwind_Backtrace(probe_frame, &saw_plugin_frame);
    if (!saw_plugin_frame || checked_value(&other) != -1)
        return -1;

    return checked_value(&sample) + ++lifetime.calls;
}
