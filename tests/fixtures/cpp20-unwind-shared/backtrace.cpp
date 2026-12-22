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

static Trace trace;
using Walk = _Unwind_Reason_Code (*)(Trace *);

extern "C" _Unwind_Reason_Code dunit_shared_unwind_bridge(Trace *, Walk);
extern "C" void dunit_shared_unwind_return();
extern "C" unsigned dunit_shared_unwind_calls();

static _Unwind_Reason_Code count_frame(_Unwind_Context *context, void *data)
{
    auto &state = *static_cast<Trace *>(data);
    if (++state.visited > 64)
        return _URC_FATAL_PHASE1_ERROR;
    const uintptr_t pc = _Unwind_GetIP(context);
    for (unsigned i = 0; i != 3; ++i) {
        if (state.expected[i] != pc)
            continue;
        if (state.matched != i)
            return _URC_FATAL_PHASE1_ERROR;
        ++state.matched;
        break;
    }
    return _URC_NO_REASON;
}

[[gnu::noinline, clang::disable_tail_calls]] static _Unwind_Reason_Code walk(Trace *state)
{
    return _Unwind_Backtrace(count_frame, state);
}

[[gnu::noinline, clang::disable_tail_calls]] static _Unwind_Reason_Code inner(Trace *state)
{
    state->expected[1] = reinterpret_cast<uintptr_t>(__builtin_return_address(0));
    return dunit_shared_unwind_bridge(state, walk);
}

[[gnu::noinline, clang::disable_tail_calls]] static _Unwind_Reason_Code outer(Trace *state)
{
    state->expected[2] = reinterpret_cast<uintptr_t>(__builtin_return_address(0));
    return inner(state);
}

struct Mapping {
    uintptr_t address;
    uintptr_t base;
    bool indexed;
};

static int inspect(dl_phdr_info *image, size_t, void *data)
{
    auto *maps = static_cast<Mapping *>(data);
    unsigned indexes = 0;
    for (unsigned i = 0; i < image->dlpi_phnum; ++i)
        if (image->dlpi_phdr[i].p_type == PT_GNU_EH_FRAME)
            ++indexes;
    for (unsigned i = 0; i < image->dlpi_phnum; ++i) {
        const auto &segment = image->dlpi_phdr[i];
        if (segment.p_type != PT_LOAD || !(segment.p_flags & PF_X))
            continue;
        const uintptr_t start = image->dlpi_addr + segment.p_vaddr;
        for (unsigned j = 0; j != 3; ++j) {
            if (maps[j].address >= start && maps[j].address - start < segment.p_memsz) {
                maps[j].base = image->dlpi_addr;
                maps[j].indexed = indexes == 1;
            }
        }
    }
    return 0;
}

int main()
{
    Mapping maps[] = {
        {reinterpret_cast<uintptr_t>(&outer), 0, false},
        {reinterpret_cast<uintptr_t>(&dunit_shared_unwind_return), 0, false},
        {reinterpret_cast<uintptr_t>(&_Unwind_Backtrace), 0, false},
    };
    dl_iterate_phdr(inspect, maps);
    for (unsigned i = 0; i != 3; ++i) {
        if (!maps[i].indexed) {
            printf("[CPP20-UNWIND-DSO] FAIL missing indexed module %u\n", i);
            return 1;
        }
        for (unsigned j = 0; j != i; ++j) {
            if (maps[i].base == maps[j].base) {
                puts("[CPP20-UNWIND-DSO] FAIL modules share a mapping");
                return 1;
            }
        }
    }
    if (dunit_shared_unwind_calls() != 0) {
        puts("[CPP20-UNWIND-DSO] FAIL bridge counter not zero");
        return 2;
    }
    trace.expected[0] = maps[1].address;
    const auto result = outer(&trace);
    if (result != _URC_END_OF_STACK || trace.matched != 3 || trace.visited < 4
            || dunit_shared_unwind_calls() != 1) {
        printf("[CPP20-UNWIND-DSO] FAIL code=%d matched=%u frames=%u\n",
               result, trace.matched, trace.visited);
        return 3;
    }
    puts("[CPP20-UNWIND-DSO] PIE and DSO DWARF walk passed");
    puts("[CPP20-UNWIND-DSO] 3 indexed modules, 3 ordered PCs");
    return 0;
}
