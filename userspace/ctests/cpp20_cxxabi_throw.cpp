#include "cpp20_cxxabi_fixture.h"

struct InnerCleanup {
    int *count;
    ~InnerCleanup() { *count += 1; }
};

[[gnu::noinline]] void raise_token(int *count, int code) {
    InnerCleanup cleanup{count};
    throw Token{code};
}
