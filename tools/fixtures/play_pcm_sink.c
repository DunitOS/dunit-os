/* Host-only sink for exercising the real play command without an audio device. */
#define _POSIX_C_SOURCE 200809L
#include <errno.h>
#include <fcntl.h>
#include <stdarg.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

int __real_open(const char *, int, ...);
ssize_t __real_write(int, const void *, size_t);
int __real_fsync(int);

static int pcm_fd = -1;
static unsigned attempts;
static int drained;

int __wrap_open(const char *name, int flags, ...)
{
    if (strcmp(name, "/dev/audio") == 0) {
        const char *output = getenv("DUNIT_TEST_PCM_PATH");
        if (!output || flags != (O_WRONLY | O_CLOEXEC | O_NONBLOCK) || pcm_fd != -1) {
            errno = EINVAL;
            return -1;
        }
        pcm_fd = __real_open(output, O_WRONLY | O_CREAT | O_EXCL, 0600);
        return pcm_fd;
    }
    if (flags & O_CREAT) {
        va_list args;
        va_start(args, flags);
        const int mode = va_arg(args, int);
        va_end(args);
        return __real_open(name, flags, mode);
    }
    return __real_open(name, flags);
}

ssize_t __wrap_write(int fd, const void *bytes, size_t count)
{
    if (fd != pcm_fd)
        return __real_write(fd, bytes, count);
    if (count % 4) {
        errno = EINVAL;
        return -1;
    }
    if (attempts++ % 3 == 0) {
        errno = EAGAIN;
        return -1;
    }
    if (attempts > 2 && getenv("DUNIT_TEST_PCM_FAIL_WRITE")) {
        errno = EPIPE;
        return -1;
    }
    const size_t max_write = 257 * 4;
    return __real_write(fd, bytes, count > max_write ? max_write : count);
}

int __wrap_fsync(int fd)
{
    if (fd == pcm_fd && !drained++) {
        errno = EAGAIN;
        return -1;
    }
    return __real_fsync(fd);
}
