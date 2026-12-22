#include "bridge.h"
#include <stdlib.h>

int read_arguments(int argc, char **argv, int *value, double *fraction) {
    if (argc != 3)
        return 0;
    char *end;
    const long integer = strtol(argv[1], &end, 10);
    if (*end || integer != 37)
        return 0;
    *value = (int)integer;
    *fraction = strtod(argv[2], &end);
    // Keep each operation live and nonconstant so the project linker must
    // select the native compiler-rt quotient and remainder helpers.
    const __uint128_t numerator = ((__uint128_t)1 << 64) + (unsigned)integer;
    volatile __uint128_t divisor = (unsigned)integer;
    return !*end && *fraction == 0.125
        && numerator / divisor == 498560650640798693ULL
        && numerator % divisor == 12;
}
