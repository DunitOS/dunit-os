#include <stdint.h>
#if !defined(__PIC__) || !defined(__dunit__) || defined(__linux__) || defined(__STRICT_ANSI__) || (__STDC_VERSION__ != 201112L)
#error Expected actual native GNU C11 PIC compilation
#endif
extern int dunit_pic_global;
int c_pic_add(int value)
{
    int result = ({ int copied = dunit_pic_global; copied + value; });
    return result;
}
