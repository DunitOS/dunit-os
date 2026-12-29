#include <stdio.h>
#include <stdint.h>
#include <string.h>
#include <unistd.h>
#include <errno.h>
_Static_assert(sizeof(int) == 4 && sizeof(size_t) == 8 &&
               sizeof(ssize_t) == 8 && sizeof(void *) == 8,
               "Dunit Rust/C bridge requires LP64");
extern int dunit_rust_transaction(int fd, uint32_t seed);

int main(void) {
    int fd[2];
    char got[64];
    size_t used = 0;
    ssize_t n;
    const char expected[] = "dunit-rust:7,11,14,18:64:\xC3\xA9\n";
    if (pipe(fd) != 0) return 20;
    if (dunit_rust_transaction(fd[1], 0) != 11) {
        close(fd[0]); close(fd[1]); return 24;
    }
    int result = dunit_rust_transaction(fd[1], 11);
    if (close(fd[1]) != 0 || result != 0) { close(fd[0]); return 21; }
    while (used < sizeof got) {
        n = read(fd[0], got + used, sizeof got - used);
        if (n < 0 && errno == EINTR) continue;
        if (n < 0) { close(fd[0]); return 22; }
        if (n == 0) break;
        used += (size_t)n;
    }
    if (close(fd[0]) != 0 || used != sizeof expected - 1 ||
        memcmp(got, expected, used) != 0) return 23;
    puts("[RUST-MUSL-BRIDGE] custom Dunit target; Rust alloc, sort, UTF-8 format and native pipe exact");
    return 0;
}
