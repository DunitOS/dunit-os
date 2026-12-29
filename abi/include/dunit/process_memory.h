#ifndef DUNIT_PROCESS_MEMORY_H
#define DUNIT_PROCESS_MEMORY_H
#include <stdint.h>
#include <dunit/syscall.h>
/* ProcessMemoryStats(out, size, version): only the caller's process owner.
 * Point-in-time resident user leaf mapping bytes. Inaccessible is a subset
 * of owned+borrowed; borrowed aliases count per mapping, not unique frames.
 * Page tables are reported separately. See abi/README.md. */
#define DUNIT_PROCESS_MEMORY_VERSION_V1 1u
#define DUNIT_PROCESS_MEMORY_BYTES_V1 40u
struct dunit_process_memory_v1 {
    uint32_t version;
    uint32_t size;
    uint64_t owned_bytes;
    uint64_t borrowed_bytes;
    uint64_t inaccessible_bytes;
    uint64_t page_table_bytes;
};
#endif
