#include <link.h>
#include <stdint.h>
#include <stdio.h>
#include <unwind.h>

#if __cplusplus != 202002L || defined(__linux__)
#error Expected native Dunit C++20
#endif

struct Trace {
    uintptr_t expected[3];
    unsigned matched;
    unsigned visited;
};

extern "C" void dunit_unwind_bridge_return();
extern "C" _Unwind_Reason_Code dunit_unwind_bridge(Trace *);

static _Unwind_Reason_Code visit(_Unwind_Context *context, void *data)
{
    auto &trace = *static_cast<Trace *>(data);
    const uintptr_t pc = _Unwind_GetIP(context);
    if (++trace.visited > 64)
        return _URC_FATAL_PHASE1_ERROR;
    for (unsigned i = 0; i < 3; ++i) {
        if (pc != trace.expected[i])
            continue;
        if (trace.matched != i)
            return _URC_FATAL_PHASE1_ERROR;
        ++trace.matched;
        break;
    }
    return _URC_NO_REASON;
}

extern "C" [[clang::disable_tail_calls]] _Unwind_Reason_Code dunit_unwind_leaf(Trace *trace)
{
    return _Unwind_Backtrace(visit, trace);
}

[[gnu::noinline, clang::disable_tail_calls]] static _Unwind_Reason_Code inner(Trace *trace)
{
    trace->expected[1] = reinterpret_cast<uintptr_t>(__builtin_return_address(0));
    return dunit_unwind_bridge(trace);
}

[[gnu::noinline, clang::disable_tail_calls]] static _Unwind_Reason_Code outer(Trace *trace)
{
    trace->expected[2] = reinterpret_cast<uintptr_t>(__builtin_return_address(0));
    return inner(trace);
}

static int count_unwind_headers(dl_phdr_info *image, size_t, void *data)
{
    auto &headers = *static_cast<unsigned *>(data);
    for (unsigned i = 0; i < image->dlpi_phnum; ++i)
        if (image->dlpi_phdr[i].p_type == PT_GNU_EH_FRAME)
            ++headers;
    return 0;
}

int main()
{
    unsigned headers = 0;
    dl_iterate_phdr(count_unwind_headers, &headers);
    if (headers != 1) {
        printf("[CPP20-UNWIND] FAIL mapped unwind headers=%u\n", headers);
        return 1;
    }

    Trace trace{};
    trace.expected[0] = reinterpret_cast<uintptr_t>(&dunit_unwind_bridge_return);
    const _Unwind_Reason_Code result = outer(&trace);
    if (result != _URC_END_OF_STACK || trace.matched != 3 || trace.visited < 4) {
        printf("[CPP20-UNWIND] FAIL result=%d matched=%u frames=%u\n",
               result, trace.matched, trace.visited);
        return 2;
    }

    printf("[CPP20-UNWIND] static DWARF walk passed (3 ordered PCs)\n");
    return 0;
}
