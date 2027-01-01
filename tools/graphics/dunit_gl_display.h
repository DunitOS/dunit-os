#ifndef DUNIT_GL_DISPLAY_H
#define DUNIT_GL_DISPLAY_H

/* Single owner, single thread, fixed display mode. Only for clients which
 * own DisplayMaster. Windowed clients use dunit_gl_draw_xrgb on SDK frames.
 * Define _GNU_SOURCE before including system headers for musl syscall(). */
#include <dunit_gl.h>
#include <dunit/syscall.h>
#include <errno.h>
#include <poll.h>
#include <unistd.h>

typedef struct {
    OSMesaContext context;
    long lease;
    struct { long handle; uint32_t *pixels; } buffers[4];
    unsigned width, height, count, next;
    size_t bytes;
    int copy, stopped;
} DunitGlDisplay;

/* Release both references to each shared buffer, even after a failed flip.
 * Device pins remain owned by the kernel until scanout retirement. */
static inline int dunit_gl_display_close(DunitGlDisplay *d) {
    if (!d) return -1;
    if (d->context) OSMesaDestroyContext(d->context);
    int rc = 0;
    for (unsigned i = 0; i < d->count; i++) {
        if (d->buffers[i].pixels &&
            syscall(SYS_MUNMAP, d->buffers[i].pixels, (d->bytes + 4095) & ~(size_t)4095) < 0)
            rc = -1;
        if (d->buffers[i].handle > 0 && syscall(SYS_HANDLE_CLOSE, d->buffers[i].handle) < 0)
            rc = -1;
    }
    if (d->lease > 0 && syscall(SYS_HANDLE_CLOSE, d->lease) < 0) rc = -1;
    *d = (DunitGlDisplay){0};
    return rc;
}

/* Start with a zero-initialized object. No raw framebuffer address is used. */
static inline int dunit_gl_display_open(DunitGlDisplay *d, unsigned count) {
    struct { uint64_t address; uint32_t width, height, pitch, padding; } fb = {0};
    if (!d || d->lease || count < 2 || count > 4 || OSMesaGetCurrentContext())
        return -1;
    long lease = syscall(SYS_HANDLE_DISPLAY_ACQUIRE);
    if (lease <= 0) return -1;
    *d = (DunitGlDisplay){.lease = lease, .count = count};
    int failure = -2;
    if (syscall(SYS_GET_FRAMEBUFFER, &fb) < 0 || !fb.width || !fb.height ||
        fb.width > INT_MAX || fb.height > INT_MAX ||
        fb.width > (SIZE_MAX - 4095) / 4 / fb.height) goto fail;
    d->width = fb.width;
    d->height = fb.height;
    d->bytes = (size_t)fb.width * fb.height * 4;
    for (unsigned i = 0; i < count; i++) {
        failure = -3;
        long handle = syscall(SYS_HANDLE_CREATE_SHARED, d->bytes);
        if (handle <= 0) goto fail;
        d->buffers[i].handle = handle;
        failure = -4;
        long address = syscall(SYS_HANDLE_MAP, handle, 0, d->bytes);
        if (address <= 0) goto fail;
        d->buffers[i].pixels = (uint32_t *)address;
    }
    failure = -5;
    d->context = OSMesaCreateContextExt(OSMESA_BGRA, 16, 0, 0, NULL);
    if (!d->context || !OSMesaMakeCurrent(d->context, d->buffers[0].pixels,
                                          GL_UNSIGNED_BYTE, d->width, d->height)) goto fail;
    OSMesaPixelStore(OSMESA_Y_UP, 0);
    glViewport(0, 0, d->width, d->height);
    if (glGetError() != GL_NO_ERROR) goto fail;
    return 0;
fail:
    {
        int saved = errno;
        dunit_gl_display_close(d);
        errno = saved;
    }
    return failure;
}

/* Damage is relative to the same buffer on its previous turn. NULL means
 * a complete redraw. A presentation error may occur AFTER a scanout switch.
 * Never let the next paint write a potentially active buffer in that case. */
static inline int dunit_gl_display_swap(DunitGlDisplay *d, const uint32_t damage[4]) {
    if (!d || d->lease <= 0 || d->stopped || OSMesaGetCurrentContext() != d->context)
        return -1;
    unsigned i = d->next;
    uint32_t *pixels = d->buffers[i].pixels;
    d->stopped = 1;
    glFinish();
    int failure = -2;
    if (glGetError() != GL_NO_ERROR) goto stop;
    if (!d->copy) {
        uint32_t fd = UINT32_MAX;
        if (syscall(SYS_DISPLAY_PRESENT_SHARED, d->buffers[i].handle, d->width,
                    d->height, damage, damage ? 1 : 0, &fd) < 0) {
            if (errno != EOPNOTSUPP) { failure = -5; goto stop; }
            d->copy = 1;
        } else {
            if (fd > INT_MAX) { failure = -6; goto stop; }
            struct pollfd fence = { .fd = (int)fd, .events = POLLIN };
            int ready = poll(&fence, 1, 2000);
            if (close(fence.fd) || ready != 1 || fence.revents != POLLIN) {
                failure = -7;
                goto stop;
            }
        }
    }
    if (d->copy && syscall(SYS_FB_PRESENT, pixels, d->width, d->height, 0, 0) < 0) {
        failure = -8;
        goto stop;
    }
    d->next = (i + 1) % d->count;
    if (!OSMesaMakeCurrent(d->context, d->buffers[d->next].pixels,
                           GL_UNSIGNED_BYTE, d->width, d->height)) {
        failure = -9;
        goto stop;
    }
    d->stopped = 0;
    return 0;
stop:
    OSMesaDestroyContext(d->context);
    d->context = NULL;
    return failure;
}

#endif
