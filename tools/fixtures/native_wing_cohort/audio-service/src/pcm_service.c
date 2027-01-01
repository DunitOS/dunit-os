#include "pcm_service.h"
#include <errno.h>
#include <limits.h>
#include <string.h>

static int16_t load_sample(const unsigned char *p) {
    const uint16_t v = pcm_load16(p);
    return (int16_t)(v <= INT16_MAX ? (int32_t)v : (int32_t)v - 65536);
}
static int16_t clip(int64_t v) {
    return (int16_t)(v > INT16_MAX ? INT16_MAX : v < INT16_MIN ? INT16_MIN : v);
}
static int enabled(const struct pcm_slot *p) {
    return p->state == PCM_RUNNING || p->state == PCM_ENDING;
}
static int can_queue(const struct pcm_slot *p) {
    return p->state == PCM_READY || p->state == PCM_RUNNING || p->state == PCM_PAUSED;
}
static void init_slot(struct pcm_slot *p) {
    /* Queue lengths, not stale samples, determine which frames may be read. */
    p->state = PCM_NEW; p->read_pos = p->queued = 0;
    p->gain = PCM_GAIN_ONE; p->mute = 0; p->next_seq = 1;
    p->submitted = p->last_epoch = p->last_frame = 0; p->device_error = 0;
}
int pcm_service_init(struct pcm_service *s, size_t peers) {
    if (!s || peers == 0 || peers > PCM_MAX_PEERS) return 0;
    s->peer_count = peers; s->epoch = s->position = 0;
    s->device_open = s->draining = 0;
    for (size_t i = 0; i < peers; ++i) init_slot(&s->peers[i]);
    return 1;
}
void pcm_disconnect(struct pcm_service *s, size_t slot) {
    if (slot < s->peer_count) init_slot(&s->peers[slot]);
}
static void refresh_drained(struct pcm_service *s) {
    for (size_t i = 0; i < s->peer_count; ++i) {
        struct pcm_slot *p = &s->peers[i];
        if (p->last_epoch && p->last_epoch == s->epoch && s->position >= p->last_frame &&
            s->position - p->last_frame >= PCM_RETIRE_BOUND_FRAMES) {
            p->last_epoch = p->last_frame = 0;
        }
        if (p->state == PCM_ENDING && !p->queued && !p->last_epoch)
            p->state = PCM_DRAINED;
    }
}
static enum pcm_result dispatch(struct pcm_slot *p, uint16_t op,
                                const unsigned char *body, size_t bytes) {
    if (op == PCM_HELLO) {
        if (bytes != 8 || pcm_load32(body) != PCM_RATE ||
            pcm_load16(body + 4) != PCM_CHANNELS || pcm_load16(body + 6) != 1)
            return PCM_BAD_FORMAT;
        if (p->state != PCM_NEW) return PCM_BAD_STATE;
        p->state = PCM_READY;
        return PCM_OK;
    }
    if (p->state == PCM_NEW) return PCM_BAD_STATE;
    if (op == PCM_DATA) {
        if (!bytes || bytes % PCM_FRAME_BYTES || bytes > PCM_MAX_DATA_FRAMES * PCM_FRAME_BYTES)
            return PCM_BAD_FORMAT;
        if (!can_queue(p)) return p->state == PCM_FAILED ? PCM_DEVICE_FAILED : PCM_BAD_STATE;
        const size_t n = bytes / PCM_FRAME_BYTES;
        if (n > PCM_RING_FRAMES - p->queued) return PCM_FULL;
        for (size_t i = 0; i < n; ++i) {
            int16_t *f = p->samples[(p->read_pos + p->queued + i) % PCM_RING_FRAMES];
            for (size_t k = 0; k < PCM_CHANNELS; ++k)
                f[k] = load_sample(body + i * PCM_FRAME_BYTES + k * 2);
        }
        p->queued += n;
        return PCM_OK;
    }
    if (op == PCM_GAIN || op == PCM_MUTE || op == PCM_CORK) {
        if (bytes != 4) return PCM_BAD_FORMAT;
        const uint32_t value = pcm_load32(body);
        if (value > (op == PCM_GAIN ? PCM_GAIN_ONE : 1u)) return PCM_BAD_FORMAT;
        if (p->state == PCM_FAILED) return PCM_DEVICE_FAILED;
        if (p->state == PCM_DRAINED || p->state == PCM_ENDING) return PCM_BAD_STATE;
        if (op == PCM_GAIN) p->gain = value;
        else if (op == PCM_MUTE) p->mute = value;
        else if (value && p->state == PCM_RUNNING) p->state = PCM_PAUSED;
        else if (!value && p->state == PCM_PAUSED) p->state = PCM_RUNNING;
        else if (p->state != (value ? PCM_PAUSED : PCM_RUNNING)) return PCM_BAD_STATE;
        return PCM_OK;
    }
    switch (op) {
    case PCM_START:
        if (bytes) return PCM_BAD_FORMAT;
        if (p->state != PCM_READY) return p->state == PCM_FAILED ? PCM_DEVICE_FAILED : PCM_BAD_STATE;
        p->state = PCM_RUNNING;
        return PCM_OK;
    case PCM_END:
        if (bytes) return PCM_BAD_FORMAT;
        if (p->state != PCM_RUNNING && p->state != PCM_PAUSED)
            return p->state == PCM_FAILED ? PCM_DEVICE_FAILED : PCM_BAD_STATE;
        p->state = PCM_ENDING; /* End consumes queued frames, even if corked. */
        return PCM_OK;
    case PCM_STATUS:
        return bytes ? PCM_BAD_FORMAT : PCM_OK;
    case PCM_RESET:
        if (bytes) return PCM_BAD_FORMAT;
        /* Cancels only unsubmitted frames. A sample already handed to the
         * device cannot be unsent; retain its fence until hardware retirement. */
        p->read_pos = p->queued = 0; p->state = PCM_READY;
        p->submitted = 0; p->device_error = 0;
        return PCM_OK;
    default:
        return PCM_UNSUPPORTED;
    }
}
int pcm_dispatch(struct pcm_service *s, size_t slot, const unsigned char *packet, size_t bytes,
                 unsigned char reply[PCM_WIRE_REPLY]) {
    if (slot >= s->peer_count || bytes < PCM_WIRE_HEADER || bytes > PCM_MAX_PACKET ||
        pcm_load32(packet) != PCM_MAGIC || pcm_load16(packet + 4) != PCM_VERSION ||
        pcm_load32(packet + 12) != bytes - PCM_WIRE_HEADER) return 0;
    struct pcm_slot *p = &s->peers[slot];
    const uint16_t op = pcm_load16(packet + 6);
    const uint32_t seq = pcm_load32(packet + 8);
    if (!p->next_seq || seq != p->next_seq || (op & 0x8000u)) return 0;
    ++p->next_seq; /* At UINT32_MAX the endpoint cannot wrap to an older request. */
    const enum pcm_result result = dispatch(p, op, packet + PCM_WIRE_HEADER, bytes - PCM_WIRE_HEADER);
    refresh_drained(s);
    pcm_header(reply, (uint16_t)(op | 0x8000u), seq, PCM_WIRE_REPLY - PCM_WIRE_HEADER);
    pcm_store32(reply + 16, result);
    pcm_store32(reply + 20, p->state);
    pcm_store32(reply + 24, can_queue(p) ? (uint32_t)(PCM_RING_FRAMES - p->queued) : 0u);
    pcm_store32(reply + 28, (uint32_t)p->device_error);
    pcm_store64(reply + 32, p->submitted);
    pcm_store64(reply + 40, s->epoch);
    return 1;
}
/* Device errors invalidate every still-live stream; no uncertain audio is
 * replayed. A client must explicitly RESET and send new data after failure. */
static int fail_device(struct pcm_service *s, const struct pcm_device *d, int e) {
    if (s->device_open) d->close(d->context);
    s->device_open = s->draining = 0; s->position = 0;
    for (size_t i = 0; i < s->peer_count; ++i) {
        struct pcm_slot *p = &s->peers[i];
        if (p->state == PCM_NEW || p->state == PCM_DRAINED) continue;
        p->read_pos = p->queued = 0; p->last_epoch = p->last_frame = 0;
        p->state = PCM_FAILED; p->device_error = e ? e : EIO;
    }
    return -1;
}
static int transient(int e) { return e == EAGAIN || e == EINTR; }
int pcm_step(struct pcm_service *s, const struct pcm_device *d) {
    refresh_drained(s);
    if (s->device_open && s->draining) {
        if (d->drain(d->context) != 0) {
            const int e = errno;
            return transient(e) ? 0 : fail_device(s, d, e);
        }
        d->close(d->context); s->device_open = s->draining = 0; s->position = 0;
        for (size_t i = 0; i < s->peer_count; ++i) {
            struct pcm_slot *p = &s->peers[i];
            if (p->last_epoch == s->epoch) p->last_epoch = p->last_frame = 0;
        }
        refresh_drained(s);
        return 1;
    }
    size_t max_queued = 0;
    int clock = 0, retiring = 0;
    for (size_t i = 0; i < s->peer_count; ++i) {
        const struct pcm_slot *p = &s->peers[i];
        if (p->state == PCM_RUNNING) clock = 1;
        if (p->state == PCM_ENDING && p->last_epoch == s->epoch) retiring = 1;
        if (enabled(p) && p->queued > max_queued) max_queued = p->queued;
    }
    if (!s->device_open) {
        /* A started client without data does not hold a hardware claim. */
        if (!max_queued) return 0;
        if (s->epoch == UINT64_MAX) return fail_device(s, d, EOVERFLOW);
        if (d->open(d->context) != 0) {
            const int e = errno;
            return transient(e) ? 0 : fail_device(s, d, e);
        }
        ++s->epoch; s->position = 0; s->device_open = 1;
        return 1;
    }
    if (!max_queued) {
        // Empty service queues do not mean the hardware's already submitted
        // runway is empty. Never advance the physical timeline with invented
        // samples. A pending END with only idle peers drains actual hardware.
        if (!clock || retiring) {
            s->draining = 1;
            return 1;
        }
        return 0;
    }
    // Real queued frames only; an absent peer contributes zero solely while
    // another peer has real data. The device remains the pacing authority.
    const size_t n = max_queued > PCM_BLOCK_FRAMES ? PCM_BLOCK_FRAMES : max_queued;
    if (s->position > UINT64_MAX - n) return fail_device(s, d, EOVERFLOW);
    for (size_t i = 0; i < s->peer_count; ++i) {
        const struct pcm_slot *p = &s->peers[i];
        if (enabled(p) && p->submitted > UINT64_MAX - n) return fail_device(s, d, EOVERFLOW);
    }
    for (size_t f = 0; f < n; ++f) {
        int64_t acc[PCM_CHANNELS] = {0, 0};
        for (size_t i = 0; i < s->peer_count; ++i) {
            const struct pcm_slot *p = &s->peers[i];
            if (!enabled(p) || p->mute || f >= p->queued) continue;
            const int16_t *samples = p->samples[(p->read_pos + f) % PCM_RING_FRAMES];
            for (size_t k = 0; k < PCM_CHANNELS; ++k)
                acc[k] += (int64_t)samples[k] * p->gain;
        }
        for (size_t k = 0; k < PCM_CHANNELS; ++k)
            pcm_store16(s->output + f * PCM_FRAME_BYTES + k * 2,
                        (uint16_t)clip(acc[k] / PCM_GAIN_ONE));
    }
    const ssize_t written = d->write(d->context, s->output, n * PCM_FRAME_BYTES);
    if (written < 0) {
        const int e = errno;
        return transient(e) ? 0 : fail_device(s, d, e);
    }
    if (written == 0 || (size_t)written > n * PCM_FRAME_BYTES || written % PCM_FRAME_BYTES)
        return fail_device(s, d, EIO);
    const size_t used_frames = (size_t)written / PCM_FRAME_BYTES;
    for (size_t i = 0; i < s->peer_count; ++i) {
        struct pcm_slot *p = &s->peers[i];
        if (!enabled(p)) continue;
        const size_t consumed = p->queued < used_frames ? p->queued : used_frames;
        if (!consumed) continue;
        p->read_pos = (p->read_pos + consumed) % PCM_RING_FRAMES;
        p->queued -= consumed; p->submitted += consumed;
        p->last_epoch = s->epoch; p->last_frame = s->position + consumed;
    }
    s->position += used_frames;
    refresh_drained(s);
    return 1;
}
void pcm_shutdown(struct pcm_service *s, const struct pcm_device *d) {
    /* EOF of every peer cancels unfinished hardware work, matching device close. */
    if (s->device_open) d->close(d->context);
    s->device_open = s->draining = 0; s->position = 0;
    for (size_t i = 0; i < s->peer_count; ++i) init_slot(&s->peers[i]);
}
