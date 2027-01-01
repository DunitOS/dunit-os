/* Offscreen software GL. The pixels are produced by Mesa in this process. */
#include <dunit_gl.h>
#include <stdio.h>

enum { SIDE = 64 };
static uint32_t storage[SIDE * SIDE + 2];

static int draw(void *user, int width, int height) {
    (void)user;
    (void)width;
    (void)height;
    printf("[GL] version=%s renderer=%s\n", glGetString(GL_VERSION), glGetString(GL_RENDERER));
    glDisable(GL_DITHER);
    glClearColor(0, 0, 1, 1);
    glClear(GL_COLOR_BUFFER_BIT | GL_DEPTH_BUFFER_BIT);
    glEnable(GL_DEPTH_TEST);
    glBegin(GL_TRIANGLES);
    for (int i = 0; i < 2; ++i) {
        const float z = i ? 0.5f : -0.5f;
        glColor3f(!i, i, 0);
        glVertex3f(-0.75f, -0.75f, z);
        glVertex3f(0.75f, -0.75f, z);
        glVertex3f(0, 0.75f, z);
    }
    glEnd();
    return 0;
}

static int verify(unsigned w, unsigned h) {
    const size_t count = w * h;
    uint32_t *pixels = storage + 1;
    storage[0] = storage[count + 1] = 0x12345678;
    if (dunit_gl_draw_xrgb(pixels, count - 1, w, h, draw, NULL) != -1) return 1;
    int rc = dunit_gl_draw_xrgb(pixels, count, w, h, draw, NULL);
    if (rc) {
        printf("[GL] draw failed rc=%d\n", rc);
        return 2;
    }
    if (storage[0] != 0x12345678 || storage[count + 1] != 0x12345678) return 3;
    const uint32_t red = 0xffff0000, blue = 0xff0000ff;
    /* Check channel order and top-down addressing with asymmetric samples. */
    if (pixels[h/2*w + w/2] != red || pixels[2*w + 2] != blue ||
        pixels[h/4*w + w/4] != blue || pixels[(3*h/4)*w + w/4] != red) return 4;
    return OSMesaGetCurrentContext() ? 5 : 0;
}

int main(void) {
    int rc = verify(SIDE, SIDE);
    if (!rc) rc = verify(48, 32);
    if (rc) return rc;
    puts("[GL] offscreen depth and pixels PASS");
    return 0;
}
