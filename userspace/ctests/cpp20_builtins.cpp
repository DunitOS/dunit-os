#include <stdio.h>
#include <string.h>
#include <unistd.h>

using wide = unsigned __int128;

constexpr wide words(unsigned long long hi, unsigned long long lo) {
    return (static_cast<wide>(hi) << 64) | lo;
}

// The volatile operands force real 128-bit helper calls and provide writable
// data outside RELRO in the PIE. Compile quotient/remainder independently.
volatile wide numerator = words(0x123456789abcdef0ULL, 0x0fedcba987654321ULL);
volatile wide divisor = words(0x12345ULL, 0xdeadbeef10203041ULL);

[[gnu::noinline]] wide quotient(wide value, wide base) {
    return value / base;
}

[[gnu::noinline]] wide remainder(wide value, wide base) {
    return value % base;
}

int main(int argc, char **argv) {
    if (argc != 2 || (strcmp(argv[1], "static") != 0 && strcmp(argv[1], "pie") != 0)) {
        puts("[CRT-BUILTINS] FAIL: expected static or pie");
        return 2;
    }
    const wide value = numerator;
    const wide base = divisor;
    if (quotient(value, base) != 0x0ffff9749760ULL ||
        remainder(value, base) != words(0x56e0ULL, 0x1540b23c6868d3c1ULL)) {
        puts("[CRT-BUILTINS] FAIL: wrong 128-bit quotient or remainder");
        return 1;
    }
    // Publish one complete record: the guest console prefixes each write.
    const char* message = strcmp(argv[1], "static") == 0
        ? "[CRT-BUILTINS] static 128-bit quotient and remainder passed\n"
        : "[CRT-BUILTINS] pie 128-bit quotient and remainder passed\n";
    const size_t size = strlen(message);
    return write(STDOUT_FILENO, message, size) == static_cast<ssize_t>(size) ? 0 : 1;
}
