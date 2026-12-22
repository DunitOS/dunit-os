#include <unistd.h>

#include "cpp20_cxxabi_fixture.h"

struct OuterCleanup {
    int *count;
    ~OuterCleanup() { *count += 10; }
};

[[gnu::noinline]] void rethrow_token(int *count) {
    OuterCleanup cleanup{count};
    try {
        raise_token(count, 47);
    } catch (const Token &token) {
        if (token.value != 47 || *count != 1)
            _exit(2);
        throw;
    }
}

int main() {
    int cleanups = 0;
    try {
        rethrow_token(&cleanups);
    } catch (const Token &token) {
        if (token.value != 47 || cleanups != 11)
            return 3;
        static constexpr char passed[] =
            "[CXXABI] static exception dispatch, cleanup, and rethrow passed\n";
        return write(STDOUT_FILENO, passed, sizeof(passed) - 1) == sizeof(passed) - 1 ? 0 : 4;
    } catch (...) {
        return 5;
    }
    return 6;
}
