#ifndef DUNIT_POSIX_DNS_TRANSACTION_H
#define DUNIT_POSIX_DNS_TRANSACTION_H

/* Forward DNS transaction policy, shared by the adapter and the fake-I/O
 * host gate. Callbacks return a nonnegative result or a negative errno. */
#include <errno.h>
#include <netdb.h>
#include <poll.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

enum {
    DUNIT_DNS_OPEN_MS = 5000,
    DUNIT_DNS_TOTAL_MS = 15000,
};

struct dunit_dns_io {
    int (*clock_ms)(void *, uint64_t *);
    int (*open)(void *, uint32_t);
    long (*write)(void *, int, const void *, size_t);
    long (*read)(void *, int, void *, size_t);
    int (*poll)(void *, int, short, int, short *);
    int (*error)(void *, int, int32_t *);
    void (*close)(void *, int);
};

static inline bool dunit_dns_clock_parts(uint64_t sec, uint64_t nsec, uint64_t *ms)
{
    if (nsec >= 1000000000)
        return false;
    uint64_t fraction = nsec / 1000000;
    if (sec > (UINT64_MAX - fraction) / 1000)
        return false;
    *ms = sec * 1000 + fraction;
    return true;
}

static inline int dunit_dns_errno(long error)
{
    return error == -ETIMEDOUT || error == -EAGAIN ? EAI_AGAIN : EAI_FAIL;
}

static inline int dunit_dns_remaining(const struct dunit_dns_io *io, void *ctx,
                                      uint64_t *last, uint64_t deadline, int *remaining)
{
    uint64_t now;
    if (io->clock_ms(ctx, &now) < 0 || now < *last)
        return EAI_FAIL;
    *last = now;
    if (now >= deadline)
        return EAI_AGAIN;
    /* Both deadlines come from the same start, at most 15,000 ms ahead. */
    *remaining = (int)(deadline - now);
    return 0;
}

static inline int dunit_dns_wait(const struct dunit_dns_io *io, void *ctx, int fd,
                                 uint64_t *last, uint64_t deadline, short need,
                                 bool reply)
{
    int remaining;
    int rc = dunit_dns_remaining(io, ctx, last, deadline, &remaining);
    if (rc)
        return rc;
    short events = 0;
    int ready = io->poll(ctx, fd, need, remaining, &events);
    rc = dunit_dns_remaining(io, ctx, last, deadline, &remaining);
    if (rc)
        return rc;
    if (ready <= 0)
        return ready == 0 ? EAI_AGAIN : dunit_dns_errno(ready);
    if (events & POLLNVAL)
        return EAI_FAIL;
    if (reply || (events & (POLLERR | POLLHUP))) {
        int32_t error = 0;
        int status = io->error(ctx, fd, &error);
        rc = dunit_dns_remaining(io, ctx, last, deadline, &remaining);
        if (rc)
            return rc;
        if (status < 0)
            return dunit_dns_errno(status);
        if (error)
            return reply && (error == -ENOENT || error == -EINVAL)
                ? EAI_NONAME : dunit_dns_errno(error);
        if (!reply && (events & (POLLERR | POLLHUP)))
            return EAI_FAIL;
    }
    return events & need ? 0 : EAI_FAIL;
}

static inline int dunit_dns_transaction(const struct dunit_dns_io *io, void *ctx,
                                        uint32_t grant, const char *name, size_t length,
                                        uint8_t *reply, size_t capacity, size_t *received)
{
    *received = 0;
    uint64_t last;
    if (io->clock_ms(ctx, &last) < 0 || last > UINT64_MAX - DUNIT_DNS_TOTAL_MS)
        return EAI_FAIL;
    uint64_t deadline = last + DUNIT_DNS_TOTAL_MS;
    uint64_t open_deadline = last + DUNIT_DNS_OPEN_MS;
    int remaining;
    int fd = io->open(ctx, grant);
    if (fd < 0) {
        int rc = dunit_dns_remaining(io, ctx, &last, open_deadline, &remaining);
        return rc ? rc : dunit_dns_errno(fd);
    }

    int rc = dunit_dns_wait(io, ctx, fd, &last, open_deadline, POLLOUT, false);
    if (rc)
        goto done;
    for (size_t sent = 0; sent < length;) {
        rc = dunit_dns_remaining(io, ctx, &last, deadline, &remaining);
        if (rc)
            goto done;
        long n = io->write(ctx, fd, name + sent, length - sent);
        rc = dunit_dns_remaining(io, ctx, &last, deadline, &remaining);
        if (rc)
            goto done;
        if (n > 0 && (size_t)n <= length - sent) {
            sent += (size_t)n;
        } else if (n == -EAGAIN) {
            rc = dunit_dns_wait(io, ctx, fd, &last, deadline, POLLOUT, false);
            if (rc)
                goto done;
        } else {
            rc = n == -EINVAL ? EAI_NONAME : dunit_dns_errno(n);
            goto done;
        }
    }

    for (;;) {
        rc = dunit_dns_remaining(io, ctx, &last, deadline, &remaining);
        if (rc)
            goto done;
        long n = io->read(ctx, fd, reply, capacity);
        rc = dunit_dns_remaining(io, ctx, &last, deadline, &remaining);
        if (rc)
            goto done;
        if (n > 0 && (size_t)n <= capacity) {
            *received = (size_t)n;
            goto done;
        }
        if (n != -EAGAIN) {
            rc = n == -ENOENT || n == -EINVAL ? EAI_NONAME : dunit_dns_errno(n);
            goto done;
        }
        rc = dunit_dns_wait(io, ctx, fd, &last, deadline, POLLIN, true);
        if (rc)
            goto done;
    }

done:
    io->close(ctx, fd);
    return rc;
}

#endif
