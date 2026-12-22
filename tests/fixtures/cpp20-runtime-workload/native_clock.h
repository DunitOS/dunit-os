#ifndef DUNIT_CPP20_WORKLOAD_NATIVE_CLOCK_H
#define DUNIT_CPP20_WORKLOAD_NATIVE_CLOCK_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

struct native_sample {
    int64_t seconds;
    int32_t nanos;
};

__attribute__((visibility("hidden"))) int workload_c_clock(int monotonic, struct native_sample *sample);

#ifdef __cplusplus
}
#endif
#endif
