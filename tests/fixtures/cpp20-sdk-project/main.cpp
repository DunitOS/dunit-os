#include "bridge.h"
#include <stdio.h>
#include <string.h>
#include <unistd.h>

#if __cplusplus != 202002L || defined(__linux__)
#error Expected native Dunit C++20
#endif

struct AddOnScopeExit {
    int& count;
    ~AddOnScopeExit() { ++count; }
};

int main(int argc, char **argv)
{
    if (argc != 2 || (strcmp(argv[1], "static") && strcmp(argv[1], "pie")))
        return 2;
    if (cpp20_c_increment_calls() != 0) {
        printf("[CPP20-SDK] FAIL C call counter was not zero-initialized\n");
        return 1;
    }
    int count = 0;
    {
        AddOnScopeExit cleanup{count};
        count = cpp20_cpp_product(7);
    }
    if (count != 65 || cpp20_c_increment_calls() != 1) {
        printf("[CPP20-SDK] FAIL initial C state or cleanup, result=%d\n", count);
        return 1;
    }
    cpp20_c_set_increment(2);
    if (cpp20_cpp_product(7) != 81 || cpp20_c_increment_calls() != 2) {
        printf("[CPP20-SDK] FAIL mutated C state was not retained\n");
        return 1;
    }
    char message[96];
    int length = snprintf(message, sizeof(message),
                          "[CPP20-SDK] %s mixed C/C++ archive passed (%d)\n", argv[1], count);
    if (length < 0 || static_cast<size_t>(length) >= sizeof(message))
        return 1;
    return write(STDOUT_FILENO, message, static_cast<size_t>(length)) != length;
}
