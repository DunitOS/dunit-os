#include "native_clock.h"

#include <time.h>

int workload_c_clock(int monotonic, struct native_sample *sample)
{
    struct timespec value;
    if (clock_gettime(monotonic ? CLOCK_MONOTONIC : CLOCK_REALTIME, &value) != 0 ||
            value.tv_nsec < 0 || value.tv_nsec >= 1000000000L)
        return 0;
    sample->seconds = value.tv_sec;
    sample->nanos = value.tv_nsec;
    return 1;
}
