#include "bridge.h"

static volatile int increment_step = 1;
static volatile unsigned increment_calls;

int cpp20_c_increment(int value)
{
    increment_calls = increment_calls + 1U;
    return value + increment_step;
}

unsigned cpp20_c_increment_calls(void)
{
    return increment_calls;
}

void cpp20_c_set_increment(int step)
{
    increment_step = step;
}
