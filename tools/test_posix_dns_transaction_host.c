/* Exercise the production DNS transaction using only scripted clock and I/O. */
#define _POSIX_C_SOURCE 200112L
#include "dns_transaction.h"
#include <assert.h>
#include <string.h>

enum operation { OPEN, POLL, WRITE, READ, ERROR };
struct step {
    enum operation op;
    long result;
    uint64_t elapsed;
    short want, ready;
    int timeout, error;
};

struct fake {
    const struct step *steps;
    size_t count, next;
    uint64_t now;
    unsigned clock_calls, fail_clock, rewind_clock, closes;
};

#define COUNT(a) (sizeof(a) / sizeof((a)[0]))
#define OPEN_FD { .op = OPEN, .result = 42 }
#define OPEN_READY { .op = POLL, .result = 1, .want = POLLOUT, .ready = POLLOUT, .timeout = 5000 }
#define WRITE_NAME { .op = WRITE, .result = 7 }
#define READ_WAIT { .op = READ, .result = -EAGAIN }
#define REPLY_READY { .op = POLL, .result = 1, .want = POLLIN, .ready = POLLIN, .timeout = 15000 }

static const struct step *advance(struct fake *f, enum operation op)
{
    assert(f->next < f->count);
    const struct step *s = &f->steps[f->next++];
    assert(s->op == op);
    f->now += s->elapsed;
    return s;
}

static int now(void *context, uint64_t *ms)
{
    struct fake *f = context;
    ++f->clock_calls;
    if (f->clock_calls == f->fail_clock)
        return -EIO;
    *ms = f->now;
    if (f->clock_calls == f->rewind_clock) {
        assert(*ms != 0);
        --*ms;
    }
    return 0;
}

static int open_dns(void *context, uint32_t grant)
{
    assert(grant == 7);
    return (int)advance(context, OPEN)->result;
}

static long write_dns(void *context, int fd, const void *buf, size_t length)
{
    assert(fd == 42 && length == 7 && memcmp(buf, "a.local", length) == 0);
    return advance(context, WRITE)->result;
}

static long read_dns(void *context, int fd, void *buf, size_t length)
{
    assert(fd == 42 && length == 32);
    long result = advance(context, READ)->result;
    if (result > 0) {
        assert(result == 4);
        memcpy(buf, "\300\000\002\014", 4);
    }
    return result;
}

static int poll_dns(void *context, int fd, short events, int timeout, short *ready)
{
    assert(fd == 42);
    const struct step *s = advance(context, POLL);
    assert(events == s->want && timeout == s->timeout);
    *ready = s->ready;
    return (int)s->result;
}

static int socket_error(void *context, int fd, int32_t *error)
{
    assert(fd == 42);
    const struct step *s = advance(context, ERROR);
    *error = s->error;
    return (int)s->result;
}

static void close_dns(void *context, int fd)
{
    struct fake *f = context;
    assert(fd == 42 && f->closes == 0);
    ++f->closes;
}

static const struct dunit_dns_io io = {
    .clock_ms = now, .open = open_dns, .write = write_dns, .read = read_dns,
    .poll = poll_dns, .error = socket_error, .close = close_dns,
};

static void check(struct fake f, int expected, unsigned closes)
{
    uint8_t bytes[32] = {0};
    size_t received = 123;
    assert(dunit_dns_transaction(&io, &f, 7, "a.local", 7, bytes, sizeof bytes, &received)
           == expected);
    assert(f.next == f.count && f.closes == closes);
    if (expected == 0) {
        assert(received == 4 && memcmp(bytes, "\300\000\002\014", 4) == 0);
    } else {
        assert(received == 0);
    }
}

static void success_and_one_budget(void)
{
    const struct step success[] = { OPEN_FD, OPEN_READY, WRITE_NAME, READ_WAIT, REPLY_READY,
                                   { .op = ERROR }, { .op = READ, .result = 4 } };
    check((struct fake){ .steps = success, .count = COUNT(success) }, 0, 1);

    /* Opening, a delayed submission and a pending reply share the 15-second
     * cap. Ready exactly at the boundary is too late, so no extra I/O occurs. */
    const struct step deadline[] = {
        { .op = OPEN, .result = 42, .elapsed = 1500 },
        { .op = POLL, .result = 1, .elapsed = 2500, .want = POLLOUT, .ready = POLLOUT, .timeout = 3500 },
        { .op = WRITE, .result = -EAGAIN, .elapsed = 1000 },
        { .op = POLL, .result = 1, .elapsed = 2000, .want = POLLOUT, .ready = POLLOUT, .timeout = 10000 },
        { .op = WRITE, .result = 7, .elapsed = 500 },
        READ_WAIT,
        { .op = POLL, .result = 1, .elapsed = 7500, .want = POLLIN, .ready = POLLIN, .timeout = 7500 },
    };
    check((struct fake){ .steps = deadline, .count = COUNT(deadline) }, EAI_AGAIN, 1);
    const struct step opening[] = { { .op = OPEN, .result = 42, .elapsed = 5000 } };
    check((struct fake){ .steps = opening, .count = COUNT(opening) }, EAI_AGAIN, 1);
    const struct step late_reply[] = {
        OPEN_FD, OPEN_READY, WRITE_NAME, { .op = READ, .result = 4, .elapsed = 15000 },
    };
    check((struct fake){ .steps = late_reply, .count = COUNT(late_reply) }, EAI_AGAIN, 1);
}

static void failures_stay_distinct(void)
{
    const struct { long error; int result; } cases[] = {
        { -ENOENT, EAI_NONAME }, { -EINVAL, EAI_NONAME },
        { -ETIMEDOUT, EAI_AGAIN }, { -EPIPE, EAI_FAIL }, { -EACCES, EAI_FAIL },
    };
    for (size_t i = 0; i < COUNT(cases); ++i) {
        long error = cases[i].error;
        const struct step read[] = { OPEN_FD, OPEN_READY, WRITE_NAME, { .op = READ, .result = error } };
        check((struct fake){ .steps = read, .count = COUNT(read) }, cases[i].result, 1);
        const struct step notified[] = { OPEN_FD, OPEN_READY, WRITE_NAME, READ_WAIT, REPLY_READY,
                                         { .op = ERROR, .error = (int)error } };
        check((struct fake){ .steps = notified, .count = COUNT(notified) }, cases[i].result, 1);
    }

    const struct step open_denied[] = { { .op = OPEN, .result = -EPERM } };
    check((struct fake){ .steps = open_denied, .count = COUNT(open_denied) }, EAI_FAIL, 0);
    const struct step open_timeout[] = { { .op = OPEN, .result = -ETIMEDOUT } };
    check((struct fake){ .steps = open_timeout, .count = COUNT(open_timeout) }, EAI_AGAIN, 0);
    const struct step write_timeout[] = { OPEN_FD, OPEN_READY, { .op = WRITE, .result = -ETIMEDOUT } };
    check((struct fake){ .steps = write_timeout, .count = COUNT(write_timeout) }, EAI_AGAIN, 1);
    const struct step no_reply[] = { OPEN_FD, OPEN_READY, WRITE_NAME, READ_WAIT,
                                     { .op = POLL, .want = POLLIN, .timeout = 15000, .elapsed = 15000 } };
    check((struct fake){ .steps = no_reply, .count = COUNT(no_reply) }, EAI_AGAIN, 1);
    const struct step invalid_poll[] = { OPEN_FD, OPEN_READY, WRITE_NAME, READ_WAIT,
                                       { .op = POLL, .result = -EINTR, .want = POLLIN, .timeout = 15000 } };
    check((struct fake){ .steps = invalid_poll, .count = COUNT(invalid_poll) }, EAI_FAIL, 1);
    const struct step service_gone[] = { OPEN_FD, OPEN_READY, WRITE_NAME, READ_WAIT,
        { .op = POLL, .result = 1, .want = POLLIN, .ready = POLLERR | POLLHUP, .timeout = 15000 },
        { .op = ERROR, .error = -EPIPE },
    };
    check((struct fake){ .steps = service_gone, .count = COUNT(service_gone) }, EAI_FAIL, 1);
}

static void expiry_wins_over_late_results(void)
{
    const struct step late_open_deny[] = { { .op = OPEN, .result = -EPERM, .elapsed = 5000 } };
    check((struct fake){ .steps = late_open_deny, .count = COUNT(late_open_deny) }, EAI_AGAIN, 0);
    const struct step late_open_error[] = {
        OPEN_FD,
        { .op = POLL, .result = 1, .want = POLLOUT, .ready = POLLERR, .timeout = 5000 },
        { .op = ERROR, .error = -EACCES, .elapsed = 5000 },
    };
    check((struct fake){ .steps = late_open_error, .count = COUNT(late_open_error) }, EAI_AGAIN, 1);
    const struct step late_write[] = {
        OPEN_FD, OPEN_READY, { .op = WRITE, .result = -EINVAL, .elapsed = 15000 },
    };
    check((struct fake){ .steps = late_write, .count = COUNT(late_write) }, EAI_AGAIN, 1);
    const struct step late_poll[] = {
        OPEN_FD, OPEN_READY, WRITE_NAME, READ_WAIT,
        { .op = POLL, .result = -EINTR, .want = POLLIN, .timeout = 15000, .elapsed = 15000 },
    };
    check((struct fake){ .steps = late_poll, .count = COUNT(late_poll) }, EAI_AGAIN, 1);

    const long errors[] = { -ENOENT, -EACCES };
    const int results[] = { EAI_NONAME, EAI_FAIL };
    for (size_t i = 0; i < COUNT(errors); ++i) {
        const struct step late_read[] = {
            OPEN_FD, OPEN_READY, WRITE_NAME, { .op = READ, .result = errors[i], .elapsed = 15000 },
        };
        check((struct fake){ .steps = late_read, .count = COUNT(late_read) }, EAI_AGAIN, 1);
        const struct step just_in_time[] = {
            OPEN_FD, OPEN_READY, WRITE_NAME, { .op = READ, .result = errors[i], .elapsed = 14999 },
        };
        check((struct fake){ .steps = just_in_time, .count = COUNT(just_in_time) }, results[i], 1);
        const struct step late_recorded[] = {
            OPEN_FD, OPEN_READY, WRITE_NAME, READ_WAIT, REPLY_READY,
            { .op = ERROR, .error = (int)errors[i], .elapsed = 15000 },
        };
        check((struct fake){ .steps = late_recorded, .count = COUNT(late_recorded) }, EAI_AGAIN, 1);
        const struct step recorded_in_time[] = {
            OPEN_FD, OPEN_READY, WRITE_NAME, READ_WAIT, REPLY_READY,
            { .op = ERROR, .error = (int)errors[i], .elapsed = 14999 },
        };
        check((struct fake){ .steps = recorded_in_time, .count = COUNT(recorded_in_time) }, results[i], 1);
    }
    const struct step late_error_query[] = {
        OPEN_FD, OPEN_READY, WRITE_NAME, READ_WAIT, REPLY_READY,
        { .op = ERROR, .result = -EIO, .elapsed = 15001 },
    };
    check((struct fake){ .steps = late_error_query, .count = COUNT(late_error_query) }, EAI_AGAIN, 1);
}

static void clock_checks(void)
{
    uint64_t ms = UINT64_MAX;
    assert(dunit_dns_clock_parts(0, 0, &ms) && ms == 0);
    assert(dunit_dns_clock_parts(1, 1500000, &ms) && ms == 1001);
    assert(!dunit_dns_clock_parts(UINT64_MAX, 0, &ms));
    assert(!dunit_dns_clock_parts(0, 1000000000, &ms));
    check((struct fake){ .fail_clock = 1 }, EAI_FAIL, 0);
    check((struct fake){ .now = UINT64_MAX - DUNIT_DNS_TOTAL_MS + 1 }, EAI_FAIL, 0);
    const struct step opened[] = { OPEN_FD };
    check((struct fake){ .steps = opened, .count = COUNT(opened), .fail_clock = 2 }, EAI_FAIL, 1);
    check((struct fake){ .steps = opened, .count = COUNT(opened), .now = 1, .rewind_clock = 2 },
          EAI_FAIL, 1);
}

int main(void)
{
    success_and_one_budget();
    failures_stay_distinct();
    expiry_wins_over_late_results();
    clock_checks();
}
