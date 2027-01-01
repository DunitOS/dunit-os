#define _GNU_SOURCE
#include "pcm_service.h"
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>
#ifdef __DUNIT__
#include <dunit/syscall.h>
#endif

struct peer {
    int fd, replying;
    unsigned char reply[PCM_WIRE_REPLY];
};
struct backend {
    int fd;
#ifdef PCM_HOST_TEST
    const char *path;
    unsigned write_calls, drain_calls;
    uint64_t bytes;
#endif
};
static int backend_open(void *context) {
    struct backend *b = context;
#ifdef PCM_HOST_TEST
    b->fd = open(b->path, O_WRONLY | O_APPEND | O_CLOEXEC | O_NOFOLLOW);
    if (b->fd >= 0) {
        struct stat st;
        if (fstat(b->fd, &st) < 0 || !S_ISREG(st.st_mode)) {
            close(b->fd); b->fd = -1; errno = EINVAL; return -1;
        }
        b->write_calls = b->drain_calls = 0;
    }
#else
    b->fd = open("/dev/audio", O_WRONLY | O_NONBLOCK | O_CLOEXEC);
#endif
    return b->fd < 0 ? -1 : 0;
}
static ssize_t backend_write(void *context, const unsigned char *data, size_t bytes) {
    struct backend *b = context;
#ifdef PCM_HOST_TEST
    /* Bounded disposable-file backend; deliberately exercise retry and short
     * writes. This is not a hardware clock or evidence of actual playback. */
    if (++b->write_calls % 2 == 0) { errno = EAGAIN; return -1; }
    if (bytes > 64 * PCM_FRAME_BYTES) bytes = 64 * PCM_FRAME_BYTES;
    if (b->bytes + bytes > 8u * 1024u * 1024u) { errno = EFBIG; return -1; }
    const ssize_t count = write(b->fd, data, bytes);
    if (count > 0) b->bytes += (size_t)count;
    return count;
#else
    return write(b->fd, data, bytes);
#endif
}
static int backend_drain(void *context) {
    struct backend *b = context;
#ifdef PCM_HOST_TEST
    if (++b->drain_calls == 1) { errno = EAGAIN; return -1; }
#endif
    return fsync(b->fd);
}
static void backend_close(void *context) {
    struct backend *b = context;
    if (b->fd >= 0) close(b->fd);
    b->fd = -1;
}
static int valid_fd(int fd) {
    if (fd <= STDERR_FILENO) return 0;
    const int flags = fcntl(fd, F_GETFL);
    if (flags < 0 || (flags & (O_ACCMODE | O_NONBLOCK)) != (O_RDWR | O_NONBLOCK))
        return 0;
    /* Restore close-on-exec immediately on the explicit inherited endpoint. */
    if (fcntl(fd, F_SETFD, FD_CLOEXEC) < 0) return 0;
#ifdef __DUNIT__
    /* Existing typed local-packet metadata operation. No registry IDs, sealed
     * attachments or endpoint discovery; validate exactly the inherited fd. */
    uint32_t info[8] = {0};
    return syscall(SYS_LOCAL_PACKET_OP, 0L, (long)fd, (long)(uintptr_t)info, (long)sizeof info, 0L, 0L) == 0 &&
           info[0] == 1 && info[1] == sizeof info && info[2] == 1 &&
           info[3] == PCM_MAX_PACKET && info[4] == 8 &&
           (info[5] & 24u) == 24u && !(info[5] & ~31u) && !info[6] && !info[7];
#else
    int type = 0; socklen_t len = sizeof type;
    return getsockopt(fd, SOL_SOCKET, SO_TYPE, &type, &len) == 0 &&
           len == sizeof type && type == SOCK_SEQPACKET;
#endif
}
static ssize_t read_packet(int fd, unsigned char *data, size_t bytes) {
#ifdef __DUNIT__
    return read(fd, data, bytes);
#else
    /* Linux test sockets can have larger packets. Detect actual datagram size
     * rather than accepting a truncated packet that begins with valid bytes. */
    return recv(fd, data, bytes, MSG_TRUNC);
#endif
}
static ssize_t write_packet(int fd, const unsigned char *data, size_t bytes) {
#ifdef __DUNIT__
    return write(fd, data, bytes);
#else
    return send(fd, data, bytes, MSG_NOSIGNAL);
#endif
}
static int retryable(int e) { return e == EINTR || e == EAGAIN; }
static void close_peer(struct pcm_service *s, struct peer *p, size_t index) {
    if (p->fd >= 0) close(p->fd);
    p->fd = -1; p->replying = 0;
    pcm_disconnect(s, index);
}
static void service_reply(struct pcm_service *s, struct peer *p, size_t index) {
    const ssize_t n = write_packet(p->fd, p->reply, sizeof p->reply);
    if (n == sizeof p->reply) p->replying = 0;
    else if (n >= 0 || !retryable(errno)) close_peer(s, p, index);
}
static int service_loop(struct pcm_service *s, struct peer peers[PCM_MAX_PEERS],
                        const struct pcm_device *d) {
    struct pollfd pf[PCM_MAX_PEERS];
    unsigned char packet[PCM_MAX_PACKET];
    size_t cursor = 0;
    int failed = 0;
    for (;;) {
        size_t live = 0;
        for (size_t i = 0; i < s->peer_count; ++i) {
            pf[i].fd = peers[i].fd;
            pf[i].events = peers[i].replying ? POLLOUT : POLLIN;
            pf[i].revents = 0;
            live += peers[i].fd >= 0;
        }
        if (!live) break;
        const int timeout = s->device_open ? 3 : 50;
        const int ready = poll(pf, s->peer_count, timeout);
        if (ready < 0 && !retryable(errno)) { perror("pcm service poll"); failed = 1; break; }
        if (ready > 0) {
            /* At most one packet per peer per round, regardless of load. A
             * blocked reply retains only one fixed-size response per slot. */
            for (size_t offset = 0; offset < s->peer_count; ++offset) {
                const size_t i = (cursor + offset) % s->peer_count;
                struct peer *p = &peers[i];
                const short flags = pf[i].revents;
                if (p->fd < 0 || !flags) continue;
                if (flags & (POLLERR | POLLHUP | POLLNVAL)) {
                    close_peer(s, p, i); continue;
                }
                if (p->replying) {
                    if (flags & POLLOUT) service_reply(s, p, i);
                    continue;
                }
                if (!(flags & POLLIN)) continue;
                const ssize_t n = read_packet(p->fd, packet, sizeof packet);
                if (n < 0 && retryable(errno)) continue;
                if (n <= 0 || (size_t)n > sizeof packet ||
                    !pcm_dispatch(s, i, packet, (size_t)n, p->reply)) {
                    /* EOF/invalid packet drops only this endpoint and its
                     * unsubmitted frames. Other clients are unaffected. */
                    close_peer(s, p, i); continue;
                }
                p->replying = 1;
                service_reply(s, p, i);
            }
            cursor = (cursor + 1) % s->peer_count;
        }
        /* Interleave at most 512 real frames with each peer round. Empty
         * queues are idle; no artificial samples are pushed into the device. */
        for (unsigned j = 0; j < 2; ++j) {
            const int step = pcm_step(s, d);
            if (step < 0) {
                failed = 1; fputs("pcm service: audio session failed; clients must reset\n", stderr);
                break;
            }
            if (!step) break;
        }
    }
    for (size_t i = 0; i < s->peer_count; ++i) close_peer(s, &peers[i], i);
    pcm_shutdown(s, d);
    return failed;
}
/* Neither entry accepts a descriptor list or negotiates a peer count. The
 * selected binary and the trusted supervisor agree on the exact fixed slots. */
#define WING_AUDIO_FD 23
#ifdef WING_AUDIO_SCOPED_PAIR
#define WING_REPLACEMENT_AUDIO_FD 24
#define WING_AUDIO_ARG "--dunit-private-wing-audio-pair"
#else
#define WING_AUDIO_ARG "--dunit-private-wing-audio"
#endif
static int network_environment_clear(void) {
    const char *names[] = {"DUNIT_NET_ROOT", "DUNIT_NET_SUPERVISOR", "DUNIT_NET_COUNT"};
    for (size_t i = 0; i < sizeof names / sizeof names[0]; ++i) {
        const char *v = getenv(names[i]);
        if (v && *v) return 0;
    }
    return 1;
}
static int only_audio_endpoint(void) {
    if (!valid_fd(WING_AUDIO_FD)) return 0;
#ifdef WING_AUDIO_SCOPED_PAIR
    if (!valid_fd(WING_REPLACEMENT_AUDIO_FD)) return 0;
#endif
    /* Existing descriptor table bound mirrors the sealed role startup gate.
     * Even CLOEXEC extra descriptors are refused in the actual child. */
    for (int fd = 3; fd < 1024; ++fd) {
        if (fd == WING_AUDIO_FD) continue;
#ifdef WING_AUDIO_SCOPED_PAIR
        if (fd == WING_REPLACEMENT_AUDIO_FD) continue;
#endif
        if (fcntl(fd, F_GETFD) >= 0 || errno != EBADF) return 0;
    }
    return 1;
}
int main(int argc, char **argv) {
    struct backend backend = {.fd = -1};
    int at = 1;
#ifdef PCM_HOST_TEST
    if (argc != 4 || strcmp(argv[at], "--test-sink")) return 2;
    backend.path = argv[at + 1]; at += 2;
#endif
    if (argc - at != 1 || strcmp(argv[at], WING_AUDIO_ARG) ||
        !network_environment_clear() || !only_audio_endpoint()) {
        fputs("Wing PCM service: fixed private startup refused\n", stderr);
        return 2;
    }
    static struct pcm_service service;
#ifdef WING_AUDIO_SCOPED_PAIR
    struct peer peers[PCM_MAX_PEERS] = {
        {.fd = WING_AUDIO_FD}, {.fd = WING_REPLACEMENT_AUDIO_FD}
    };
    if (!pcm_service_init(&service, 2)) return 2;
#else
    struct peer peers[PCM_MAX_PEERS] = {{.fd = WING_AUDIO_FD}};
    if (!pcm_service_init(&service, 1)) return 2;
#endif
    const struct pcm_device device = {&backend, backend_open, backend_write, backend_drain, backend_close};
    return service_loop(&service, peers, &device);
}
