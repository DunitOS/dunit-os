/* Standalone development candidate; not an OS ABI or PulseAudio protocol. */
#ifndef DUNIT_PCM_SERVICE_H
#define DUNIT_PCM_SERVICE_H
#include <stddef.h>
#include <stdint.h>
#include <sys/types.h>

#include "pcm_wire.h"

/* Authenticated identity is the caller's private slot, not a field in a
 * command. The service thread owns all slots and device state. */
struct pcm_slot {
    enum pcm_state state;
    int16_t samples[PCM_RING_FRAMES][PCM_CHANNELS];
    size_t read_pos, queued;
    uint32_t gain, mute, next_seq;
    uint64_t submitted, last_epoch, last_frame;
    int device_error;
};
struct pcm_service {
    struct pcm_slot peers[PCM_MAX_PEERS];
    size_t peer_count;
    uint64_t epoch, position;
    int device_open, draining;
    /* Explicit wire byte order for every PCM block, even on a host test. */
    unsigned char output[PCM_BLOCK_FRAMES * PCM_FRAME_BYTES];
};
struct pcm_device {
    void *context;
    int (*open)(void *context); /* 0 or -1 with errno */
    ssize_t (*write)(void *context, const unsigned char *data, size_t bytes);
    int (*drain)(void *context); /* 0, or -1 with errno (EAGAIN pending) */
    void (*close)(void *context); /* abort or finish this single session */
};

int pcm_service_init(struct pcm_service *s, size_t peers);
void pcm_disconnect(struct pcm_service *s, size_t slot);
/* True iff a complete reply is generated; false means close malformed peer.
 * A valid request consumes exactly one sequence number. No partial enqueue. */
int pcm_dispatch(struct pcm_service *s, size_t slot,
                 const unsigned char *packet, size_t bytes,
                 unsigned char reply[PCM_WIRE_REPLY]);
/* At most one bounded device operation. Return 1 if progress, 0 if idle or
 * EAGAIN/EINTR, -1 if failure was recorded for affected streams. */
int pcm_step(struct pcm_service *s, const struct pcm_device *d);
void pcm_shutdown(struct pcm_service *s, const struct pcm_device *d);
#endif
