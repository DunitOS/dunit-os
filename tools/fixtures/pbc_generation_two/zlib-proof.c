/* A fixed native execution witness linked to a historically reviewed libz.a. */
#include <stdio.h>
#include <string.h>
#include <zlib.h>

int main(void) {
    static const unsigned char message[] = "Dunit PBC second generation: zlib stream";
    unsigned char compressed[256], restored[sizeof message];
    uLongf compressed_size = sizeof compressed, restored_size = sizeof restored;
    if (compress2(compressed, &compressed_size, message, sizeof message, Z_BEST_COMPRESSION) != Z_OK ||
        uncompress(restored, &restored_size, compressed, compressed_size) != Z_OK ||
        restored_size != sizeof message || memcmp(restored, message, sizeof message) != 0)
        return 1;
    printf("[PBC-ZLIB-PROOF] version=%s native compressed roundtrip PASS\n", zlibVersion());
    return 0;
}
