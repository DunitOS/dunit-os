/* QMP verifies the display independently after each synchronous presentation. */
#define _GNU_SOURCE
#include <dunit_gl_display.h>
#include <stdio.h>

static const uint32_t patch[] = {17, 29, 61, 43};
static const unsigned char colors[][3] = {
    {32, 63, 91}, {16, 105, 88}, {126, 54, 74}, {96, 75, 156}
};

static void draw(unsigned frame, int height) {
    if (frame == 4) {
        /* A was evicted. A tiny update must recreate its whole host image. */
        glEnable(GL_SCISSOR_TEST);
        glScissor(patch[0], height - patch[1] - patch[3], patch[2], patch[3]);
        glClearColor(1, 1, 1, 1);
        glClear(GL_COLOR_BUFFER_BIT);
        return;
    }
    const unsigned char *rgb = colors[frame];
    glClearColor(rgb[0]/255.f, rgb[1]/255.f, rgb[2]/255.f, 1);
    glClear(GL_COLOR_BUFFER_BIT);
    glColor3ub(241, 161, 41);
    int x = 97 + frame * 83;
    glRecti(x, 109, x + 217, 240);
    glColor3ub(60, 211, 226);
    glRecti(x + 95, 188, x + 264, 314);
}

static int capture(unsigned frame, int copy) {
    printf("[GL-SCANOUT] frame=%u %s\n", frame, copy ? "copy" : "fenced");
    fflush(stdout);
    for (int i = 0; i < 3000; ++i) {
        long event = syscall(SYS_GET_KEY_EVENT);
        if (event < 0) syscall(SYS_SLEEP, 10);
        else if (((event >> 16) & 255) && !((event >> 8) & 255) &&
                 ((event >> 24) & 255) == 0x3f + frame) return 0;
    }
    return -1;
}

int main(void) {
    DunitGlDisplay display = {0};
    int rc = dunit_gl_display_open(&display, 4);
    if (rc) {
        printf("[GL-SCANOUT] FAIL open rc=%d errno=%d\n", rc, errno);
        return 1;
    }
    /* Projection and GL state must survive all back-buffer rotations. */
    glDisable(GL_DITHER);
    glOrtho(0, display.width, display.height, 0, -1, 1);
    for (unsigned frame = 0; frame < 5; frame++) {
        draw(frame, display.height);
        rc = dunit_gl_display_swap(&display, frame == 4 ? patch : NULL);
        if (!rc) rc = capture(frame, display.copy);
        if (rc) {
            printf("[GL-SCANOUT] FAIL frame=%u rc=%d errno=%d\n", frame, rc, errno);
            break;
        }
    }
    if (dunit_gl_display_close(&display) || rc || OSMesaGetCurrentContext()) return 2;
    /* Reacquire with double buffering. A GL error must stop publication
     * and prevent a retry until the caller closes the failed display. */
    if (dunit_gl_display_open(&display, 2)) return 3;
    glEnable(0xffffffffu);
    int stopped = dunit_gl_display_swap(&display, NULL) == -2 &&
                  !OSMesaGetCurrentContext() && dunit_gl_display_swap(&display, NULL) == -1;
    if (dunit_gl_display_close(&display) || !stopped) return 4;
    puts("[GL-SCANOUT] released");
    return 0;
}
