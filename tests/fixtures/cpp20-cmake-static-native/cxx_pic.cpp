#include <stdexcept>
#include <string>
#if !defined(__PIC__) || !defined(__dunit__) || defined(__linux__) || (__cplusplus != 201703L)
#error Expected actual native C++17 PIC compilation
#endif
extern "C" int dunit_pic_global;
extern "C" int c_pic_add(int value);
std::string cxx_pic_label(int value)
{
    return std::string("PIC-") + std::to_string(c_pic_add(value));
}
void cxx_pic_throw()
{
    throw std::runtime_error("C++17-PIC-" + std::to_string(dunit_pic_global));
}
