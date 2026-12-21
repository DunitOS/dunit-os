#include "bridge.h"

template<typename T>
concept Scalar = requires(T n) { n * n; };

template<Scalar T>
constexpr T square(T value)
{
    return value * value;
}

static_assert(square(3) == 9);

extern "C" int cpp20_cpp_product(int value)
{
    return square(cpp20_c_increment(value));
}
