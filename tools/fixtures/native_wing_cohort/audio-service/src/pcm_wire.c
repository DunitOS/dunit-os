#include "pcm_wire.h"

uint16_t pcm_load16(const unsigned char *p) {
    return (uint16_t)((uint16_t)p[0] | (uint16_t)p[1] << 8);
}
uint32_t pcm_load32(const unsigned char *p) {
    return (uint32_t)pcm_load16(p) | (uint32_t)pcm_load16(p + 2) << 16;
}
uint64_t pcm_load64(const unsigned char *p) {
    return (uint64_t)pcm_load32(p) | (uint64_t)pcm_load32(p + 4) << 32;
}
void pcm_store16(unsigned char *p, uint16_t v) {
    p[0] = (unsigned char)v; p[1] = (unsigned char)(v >> 8);
}
void pcm_store32(unsigned char *p, uint32_t v) {
    pcm_store16(p, (uint16_t)v); pcm_store16(p + 2, (uint16_t)(v >> 16));
}
void pcm_store64(unsigned char *p, uint64_t v) {
    pcm_store32(p, (uint32_t)v); pcm_store32(p + 4, (uint32_t)(v >> 32));
}
void pcm_header(unsigned char *p, uint16_t op, uint32_t seq, uint32_t length) {
    pcm_store32(p, PCM_MAGIC); pcm_store16(p + 4, PCM_VERSION);
    pcm_store16(p + 6, op); pcm_store32(p + 8, seq); pcm_store32(p + 12, length);
}
