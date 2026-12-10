#include <stdio.h>
#include <unistd.h>

#if __cplusplus != 202002L || defined(__linux__)
#error This fixture requires the native Dunit C++20 target.
#endif

namespace {
template<class Value>
concept Multipliable = requires(Value value) { value * value; };

template<Multipliable Value>
constexpr Value signature(Value value)
{
    return value * value + Value{42};
}

consteval unsigned initial_seed()
{
    return 6;
}

constinit volatile unsigned startup_seed = initial_seed();
unsigned startup_signature;

struct Startup {
    Startup() { startup_signature = signature(startup_seed); }
};

Startup startup;
}

static_assert(signature(4) == 58);

int main(int argc, char **argv)
{
    if (argc != 2 || startup_signature != 78) {
        printf("[CPP20] FAIL argc=%d constructor=%u\n", argc, startup_signature);
        return 1;
    }
    char message[96];
    int length = snprintf(message, sizeof(message),
                          "[CPP20] %s concepts, consteval and native constructor passed (%u)\n",
                          argv[1], startup_signature);
    if (length < 0 || static_cast<size_t>(length) >= sizeof(message))
        return 1;
    return write(STDOUT_FILENO, message, static_cast<size_t>(length)) != length;
}
