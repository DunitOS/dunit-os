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

#include "pcm_mix.h"

enum { RATE = 48000, CHANNELS = PCM_CHANNELS, BLOCK_FRAMES = 1024 };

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

struct mix_input {
    const char *path;
    ma_decoder *decoder;
    int ended;
};

static int read_mix_block(struct mix_input *input, int16_t *pcm, size_t *frames)
{
    *frames = 0;
    while (!input->ended && *frames < BLOCK_FRAMES) {
        ma_uint64 count = 0;
        const size_t room = BLOCK_FRAMES - *frames;
        const ma_result result = ma_decoder_read_pcm_frames(
            input->decoder, pcm + *frames * CHANNELS, room, &count);
        if (result != MA_SUCCESS && result != MA_AT_END) {
            fprintf(stderr, "play: %s: %s\n", input->path, ma_result_description(result));
            return -1;
        }
        if (count > room) {
            fprintf(stderr, "play: %s: invalid decoded frame count\n", input->path);
            return -1;
        }
        *frames += (size_t)count;
        input->ended = result == MA_AT_END || count == 0;
    }
    return 0;
}

static int play_mix(int fd, struct mix_input first, struct mix_input second)
{
    int16_t a[BLOCK_FRAMES * CHANNELS], b[BLOCK_FRAMES * CHANNELS];
    uint64_t total = 0;
    for (;;) {
        size_t a_frames, b_frames;
        if (read_mix_block(&first, a, &a_frames) < 0 ||
            read_mix_block(&second, b, &b_frames) < 0)
            return 1;
        if (total == 0 && (a_frames == 0 || b_frames == 0)) {
            fprintf(stderr, "play: %s: no decodable audio frames\n",
                    a_frames == 0 ? first.path : second.path);
            return 1;
        }
        const size_t frames = pcm_mix_stereo(a, a_frames, b, b_frames);
        if (frames == 0)
            break;
        if (write_frames(fd, a, frames, &total) < 0) {
            fprintf(stderr, "play: PCM write after %" PRIu64 " submitted frames: %s\n",
                    total, pcm_error());
            return 1;
        }
    }
    if (drain(fd) < 0) {
        fprintf(stderr, "play: PCM drain after %" PRIu64 " submitted frames: %s\n",
                total, pcm_error());
        return 1;
    }
    // Emit one native stdout record; libc's formatted stream writes can be
    // split into separate records by the terminal service.
    char record[96];
    const int len = snprintf(record, sizeof(record),
                             "play: mix: completed %" PRIu64 " frames at %d Hz\n", total, RATE);
    if (len < 0 || (size_t)len >= sizeof(record) || write(STDOUT_FILENO, record, (size_t)len) != len) {
        fputs("play: could not report mix completion\n", stderr);
        return 1;
    }
    return 0;
}

static int init_decoder(const char *path, const ma_decoder_config *config, ma_decoder *decoder)
{
    const ma_result result = ma_decoder_init_file(path, config, decoder);
    if (result != MA_SUCCESS) {
        fprintf(stderr, "play: %s: cannot open or decode audio (%s)\n",
                path, ma_result_description(result));
        return -1;
    }
    return 0;
}

int main(int argc, char **argv)
{
    const int mix = argc == 4 && strcmp(argv[1], "--mix") == 0;
    if (argc != 2 && !mix) {
        fprintf(stderr, "usage: play FILE | play --mix FIRST SECOND\n"
                        "formats: WAV, MP3, FLAC, Ogg Vorbis\n");
        return 2;
    }
    ma_decoder_config config = ma_decoder_config_init(ma_format_s16, CHANNELS, RATE);
    ma_decoder first, second;
    const char *first_path = argv[mix ? 2 : 1];
    if (init_decoder(first_path, &config, &first) < 0)
        return 1;
    if (mix && init_decoder(argv[3], &config, &second) < 0) {
        ma_decoder_uninit(&first);
        return 1;
    }
    int fd = open("/dev/audio", O_WRONLY | O_CLOEXEC | O_NONBLOCK);
    int status;
    if (fd < 0) {
        perror("play: /dev/audio");
        status = 1;
    } else {
        if (mix) {
            const struct mix_input a = { first_path, &first, 0 };
            const struct mix_input b = { argv[3], &second, 0 };
            status = play_mix(fd, a, b);
        } else {
            status = play(first_path, fd, &first);
        }
        close(fd);
    }
    if (mix)
        ma_decoder_uninit(&second);
    ma_decoder_uninit(&first);
    return status;
}
