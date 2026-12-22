#ifndef DUNIT_PLAY_PCM_MIX_H
#define DUNIT_PLAY_PCM_MIX_H

#include <stddef.h>
#include <stdint.h>
#include <string.h>

enum { PCM_CHANNELS = 2 };

/* The two S16 stereo buffers are distinct. The first buffer has room for the
 * longer block; return the number of frames to write. An exhausted stream
 * contributes silence, so the other stream's tail remains at its own level. */
static inline size_t pcm_mix_stereo(int16_t *first, size_t first_frames,
                                    const int16_t *second, size_t second_frames)
{
    const size_t overlap = first_frames < second_frames ? first_frames : second_frames;
    for (size_t i = 0; i < overlap * PCM_CHANNELS; ++i) {
        const int32_t sum = (int32_t)first[i] + (int32_t)second[i];
        first[i] = sum > INT16_MAX ? INT16_MAX : sum < INT16_MIN ? INT16_MIN : (int16_t)sum;
    }
    if (second_frames > first_frames) {
        const size_t offset = first_frames * PCM_CHANNELS;
        memcpy(first + offset, second + offset,
               (second_frames - first_frames) * PCM_CHANNELS * sizeof(*first));
        return second_frames;
    }
    return first_frames;
}

#endif
