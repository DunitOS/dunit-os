#pragma once

#ifdef __cplusplus
#include <string>
struct runtime_error { int code; };
std::string convert_and_throw(int value, double fraction, unsigned &cleanups);
extern "C" {
#endif
int read_arguments(int argc, char **argv, int *value, double *fraction);
#ifdef __cplusplus
}
#endif
