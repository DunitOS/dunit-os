#include <stddef.h>
#include <stdint.h>
#define N (20u * 1024u * 1024u)
/* A read-only native DSO payload, deliberately larger than the MemFS write cap. */
static const unsigned char payload[N] = {
    [0] = 0x31, [(16u * 1024u * 1024u)-1] = 0x42,
    [16u * 1024u * 1024u] = 0x53, [N-1] = 0x64
};
unsigned large_dso_at(size_t offset) {
    return offset < N ? payload[offset] : 256u;
}
