#define _POSIX_C_SOURCE 200809L
#define MA_NO_DEVICE_IO
#define MA_NO_THREADING
#define MA_NO_RUNTIME_LINKING
#define MA_NO_RESOURCE_MANAGER
#define MA_NO_NODE_GRAPH
#define MA_NO_ENGINE
#define MA_NO_ENCODING
#define MA_NO_GENERATION
#define MA_NO_SSE2
#define MA_NO_AVX2
#define MA_DR_FLAC_NO_SIMD

#define STB_VORBIS_HEADER_ONLY
#include "stb_vorbis.c"
#define MINIAUDIO_IMPLEMENTATION
#include "miniaudio.h"
#undef STB_VORBIS_HEADER_ONLY
#include "stb_vorbis.c"

#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <stdio.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

enum { RATE = 48000, CHANNELS = 2, BLOCK_FRAMES = 1024 };

static int wait_for_audio(void)
{
    const struct timespec delay = { .tv_sec = 0, .tv_nsec = 5000000 };
    return nanosleep(&delay, NULL);
}

static int write_frames(int fd, const int16_t *samples, size_t frames, uint64_t *submitted)
{
    const unsigned char *bytes = (const unsigned char *)samples;
    size_t remaining = frames * CHANNELS * sizeof(*samples);
    while (remaining > 0) {
        ssize_t count = write(fd, bytes, remaining);
        if (count > 0) {
            bytes += count;
            remaining -= (size_t)count;
            *submitted += (size_t)count / (CHANNELS * sizeof(*samples));
        } else if (count < 0 && errno == EAGAIN) {
            if (wait_for_audio() < 0)
                return -1;
        } else {
            if (count == 0)
                errno = EIO;
            return -1;
        }
    }
    return 0;
}

static int drain(int fd)
{
    while (fsync(fd) < 0) {
        if (errno != EAGAIN || wait_for_audio() < 0)
            return -1;
    }
    return 0;
}

static const char *pcm_error(void)
{
    return errno == EPIPE ? "audio buffer underrun" : strerror(errno);
}

static int play(const char *path, int fd, ma_decoder *decoder)
{
    int16_t pcm[BLOCK_FRAMES * CHANNELS];
    uint64_t total = 0;
    for (;;) {
        ma_uint64 frames = 0;
        ma_result result = ma_decoder_read_pcm_frames(decoder, pcm, BLOCK_FRAMES, &frames);
        if (result != MA_SUCCESS && result != MA_AT_END) {
            fprintf(stderr, "play: %s: %s\n", path, ma_result_description(result));
            return 1;
        }
        if (write_frames(fd, pcm, (size_t)frames, &total) < 0) {
            fprintf(stderr, "play: PCM write after %" PRIu64 " submitted frames: %s\n",
                    total, pcm_error());
            return 1;
        }
        if (result == MA_AT_END || frames == 0)
            break;
    }
    if (total == 0) {
        fprintf(stderr, "play: %s: no decodable audio frames\n", path);
        return 1;
    }
    if (drain(fd) < 0) {
        fprintf(stderr, "play: PCM drain after %" PRIu64 " submitted frames: %s\n",
                total, pcm_error());
        return 1;
    }
    printf("play: %s: completed %" PRIu64 " frames at %d Hz\n", path, total, RATE);
    return 0;
}

int main(int argc, char **argv)
{
    if (argc != 2) {
        fprintf(stderr, "usage: play FILE\nformats: WAV, MP3, FLAC, Ogg Vorbis\n");
        return 2;
    }
    ma_decoder_config config = ma_decoder_config_init(ma_format_s16, CHANNELS, RATE);
    ma_decoder decoder;
    ma_result result = ma_decoder_init_file(argv[1], &config, &decoder);
    if (result != MA_SUCCESS) {
        fprintf(stderr, "play: %s: cannot open or decode audio (%s)\n",
                argv[1], ma_result_description(result));
        return 1;
    }
    int fd = open("/dev/audio", O_WRONLY | O_CLOEXEC | O_NONBLOCK);
    if (fd < 0) {
        perror("play: /dev/audio");
        ma_decoder_uninit(&decoder);
        return 1;
    }
    int status = play(argv[1], fd, &decoder);
    close(fd);
    ma_decoder_uninit(&decoder);
    return status;
}
