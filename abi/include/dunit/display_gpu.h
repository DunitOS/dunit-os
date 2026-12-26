#ifndef DUNIT_DISPLAY_GPU_H
#define DUNIT_DISPLAY_GPU_H
#include <stdint.h>
/* v1, little-endian. Syscall DisplayGpuOp(op, request, request_bytes).
 * No external resources, asynchronous fences, or application DMA in v1.
 * GPU_CANARY returns only after device work and verified readback complete. */
#define DUNIT_GPU_QUERY 0u
#define DUNIT_GPU_CANARY 1u
#define DUNIT_GPU_GLASS 2u
#define DUNIT_GPU_GLASS_QUERY 3u
#define DUNIT_GPU_GLASS_LIMIT 127u
#define DUNIT_GPU_CANARY_FEATURE 1u
#define DUNIT_GPU_ABI_VERSION 1u
#define DUNIT_GPU_LIMIT 64u
struct dunit_gpu_header {
    uint16_t version;
    uint16_t size;
    uint32_t reserved;
};
struct dunit_gpu_canary {
    struct dunit_gpu_header h;
    uint32_t width;
    uint32_t height;
    uint32_t xrgb;
    uint32_t reserved;
};
/* Fixed Glass tile: exact 32-byte header then width*height LE opaque
 * pixels. The syscall replaces only the caller's own request with completed
 * pixels. Bounds/mapping checked; no direct caller DMA. */
struct dunit_gpu_glass {
    struct dunit_gpu_header h;
    uint32_t width, height, radius, blur, refraction, tint_argb;
    /* tightly packed LE XRGB follows at offset 32 */
};
/* QUERY result: capability bits, width and height packed into positive i64:
 * bits 0..15 feature flags, bits 16..31 width, bits 32..47 height.
 * Negative errno, not 0, on unsupported hardware or device failure.
 * CANARY request has exact length 24 and returns zero only on GPU completion. */
#endif
