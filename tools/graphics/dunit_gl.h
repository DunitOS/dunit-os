#ifndef DUNIT_GL_H
#define DUNIT_GL_H

#include <GL/osmesa.h>
#include <limits.h>
#include <stddef.h>
#include <stdint.h>

/* Render into the SDK's unpublished x86_64 XRGB8888 Frame::pixels_mut().
 * The callback owns only GL drawing, never the context or the buffer.
 * Each call is independent so a configure/retry can replace the geometry. */
typedef int (*DunitGlPaint)(void *user, int width, int height);

static inline int dunit_gl_draw_xrgb(uint32_t *pixels, size_t count,
                                     unsigned width, unsigned height,
                                     DunitGlPaint paint, void *user) {
    if (!pixels || !paint || !width || !height || width > INT_MAX || height > INT_MAX ||
        width > SIZE_MAX / sizeof(*pixels) / height ||
        count != (size_t)width * height || OSMesaGetCurrentContext()) return -1;

    OSMesaContext ctx = OSMesaCreateContextExt(OSMESA_BGRA, 16, 0, 0, NULL);
    if (!ctx) return -2;
    int status = -3;
    if (OSMesaMakeCurrent(ctx, pixels, GL_UNSIGNED_BYTE, width, height)) {
        OSMesaPixelStore(OSMESA_Y_UP, 0);
        glViewport(0, 0, width, height);
        status = paint(user, (int)width, (int)height);
        glFinish();
        if (glGetError() != GL_NO_ERROR && status == 0) status = -4;
    }
    OSMesaDestroyContext(ctx);
    return status;
}

#endif
