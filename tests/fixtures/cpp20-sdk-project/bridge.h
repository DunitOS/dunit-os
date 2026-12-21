#ifndef CPP20_SDK_BRIDGE_H
#define CPP20_SDK_BRIDGE_H

#ifdef __cplusplus
extern "C" {
#endif
int cpp20_c_increment(int value);
unsigned cpp20_c_increment_calls(void);
void cpp20_c_set_increment(int step);
int cpp20_cpp_product(int value);
#ifdef __cplusplus
}
#endif

#endif
