/* Private candidate PCM wire, not public OS or PulseAudio ABI. */
#ifndef DUNIT_PCM_WIRE_H
#define DUNIT_PCM_WIRE_H
#include <stddef.h>
#include <stdint.h>

#define PCM_RATE 48000u
#define PCM_CHANNELS 2u
#define PCM_FRAME_BYTES 4u
#define PCM_MAX_PEERS 8u
#define PCM_RING_FRAMES 8192u
#define PCM_MAX_PACKET 4096u
#define PCM_MAX_DATA_FRAMES 960u
#define PCM_BLOCK_FRAMES 256u
#define PCM_GAIN_ONE 32768u
#define PCM_WIRE_HEADER 16u
#define PCM_WIRE_REPLY 48u
#define PCM_VERSION 1u
/* "DPCM" in little endian. */
#define PCM_MAGIC UINT32_C(0x4d435044)
/* Conservative non-idle completion: 128KiB ring + the existing HDA
 * final-drain silence (4 * 8192 bytes), at four bytes per frame.
 * This is a submission/retirement bound, not a measured audio playhead. */
#define PCM_RETIRE_BOUND_FRAMES UINT64_C(40960)

enum pcm_op {
    PCM_HELLO = 1, PCM_DATA, PCM_START, PCM_CORK, PCM_GAIN, PCM_MUTE,
    PCM_END, PCM_STATUS, PCM_RESET
};
enum pcm_state {
    PCM_NEW = 0, PCM_READY, PCM_RUNNING, PCM_PAUSED, PCM_ENDING,
    PCM_DRAINED, PCM_FAILED
};
enum pcm_result {
    PCM_OK = 0, PCM_BAD_STATE, PCM_BAD_FORMAT, PCM_FULL, PCM_UNSUPPORTED,
    PCM_DEVICE_FAILED
};

uint16_t pcm_load16(const unsigned char *p);
uint32_t pcm_load32(const unsigned char *p);
uint64_t pcm_load64(const unsigned char *p);
void pcm_store16(unsigned char *p, uint16_t value);
void pcm_store32(unsigned char *p, uint32_t value);
void pcm_store64(unsigned char *p, uint64_t value);
void pcm_header(unsigned char *p, uint16_t op, uint32_t seq, uint32_t length);
#endif
