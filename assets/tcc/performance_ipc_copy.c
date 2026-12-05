/* OP8 fixed-work round trips through ordinary IPC and shared pages. */
#include <dunit/errno.h>
#include <dunit/rights.h>
#include <dunit/syscall.h>
#include <spawn.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

enum {
    PAGE_BYTES = 4096, CHUNK_BYTES = 256, ROUNDS = 256, TRIALS = 6,
    INLINE_MAX = 16 * 1024, SHARED_MAX = 64 * 1024,
};
enum { READY = 0x65ad, READ_MAP = DUNIT_RIGHT_READ | DUNIT_RIGHT_MAP };
enum Transport { INLINE, SHARED, REMAP, FRESH };

struct Channel {
    uint32_t peer;
    enum Transport transport;
    size_t bytes;
    long handle;
    uint32_t *mapping;
};
extern char **environ;
extern long native_call(long number, long a, long b, long c, long d, long e, long f);
__asm__(
    ".text\n"
    ".globl native_call\n"
    "native_call:\n"
    "mov %rdi, %rax\n"
    "mov %rsi, %rdi\n"
    "mov %rdx, %rsi\n"
    "mov %rcx, %rdx\n"
    "mov %r8, %r10\n"
    "mov %r9, %r8\n"
    "mov 8(%rsp), %r9\n"
    "syscall\n"
    "ret\n"
);
#define call3(n, a, b, c) native_call((n), (a), (b), (c), 0, 0, 0)

static void fail(const char *stage, long result) {
    fprintf(stderr, "[IPC-COPY-BENCH] FAIL %s result=%ld\n", stage, result);
    exit(1);
}

static uint64_t now(void) {
    struct timespec stamp;
    if (clock_gettime(CLOCK_MONOTONIC, &stamp))
        fail("clock", -1);
    return (uint64_t)stamp.tv_sec * 1000000000ull + stamp.tv_nsec;
}

static void send(uint32_t peer, const void *data, size_t size) {
    long result = call3(SYS_SEND_MESSAGE, peer, (long)data, size);
    if (result != (long)size)
        fail("send", result);
}

static void receive(uint32_t peer, void *data, size_t size, uint32_t *attachment) {
    uint64_t deadline = now() + 10000000000ull;
    for (;;) {
        uint32_t sender = 0;
        long result = attachment
            ? native_call(SYS_IPC_RECEIVE_HANDLE, (long)data, size, (long)&sender,
                          (long)attachment, 0, 0)
            : call3(SYS_RECEIVE_MESSAGE_FROM, (long)data, size, (long)&sender);
        if (result == (long)size && sender == peer)
            return;
        if (result != -DUNIT_EAGAIN || now() >= deadline)
            fail("receive", result);
        result = call3(SYS_WAIT_EVENT, 1000, 0, 0);
        if (result < 0)
            fail("wait", result);
    }
}

static void send_word(uint32_t peer, uint32_t value) {
    send(peer, &value, sizeof value);
}

static void expect_word(uint32_t peer, uint32_t expected) {
    uint32_t value = 0;
    receive(peer, &value, sizeof value, NULL);
    if (value != expected)
        fail("control sequence", value);
}

static uint32_t *map_handle(long handle, size_t bytes) {
    if (handle <= 0)
        fail("create or receive handle", handle);
    long address = call3(SYS_HANDLE_MAP, handle, 0, bytes);
    if (address <= 0)
        fail("map handle", address);
    return (uint32_t *)address;
}

static void unmap(uint32_t *words, size_t bytes) {
    size_t length = (bytes + PAGE_BYTES - 1) & ~(size_t)(PAGE_BYTES - 1);
    long result = call3(SYS_MUNMAP, (long)words, length, 0);
    if (result)
        fail("unmap", result);
}

static void close_handle(long handle) {
    long result = call3(SYS_HANDLE_CLOSE, handle, 0, 0);
    if (result)
        fail("close handle", result);
}

static void enable_attachments(void) {
    uint32_t sender = 0, packet = 0, handle = 0;
    long result = native_call(SYS_IPC_RECEIVE_HANDLE, (long)&packet, sizeof packet,
                              (long)&sender, (long)&handle, 0, 0);
    if (result != -DUNIT_EAGAIN)
        fail("opt in", result);
}

static void attach(uint32_t peer, long handle, uint32_t rights, void *packet, size_t size) {
    long result = native_call(SYS_IPC_SEND_HANDLE, peer, handle, rights, (long)packet, size, 0);
    if (result != (long)size)
        fail("attach handle", result);
}

static void verify_rights(uint32_t handle, uint32_t expected) {
    long rights = call3(SYS_HANDLE_RIGHTS, handle, 0, 0);
    if (rights != expected)
        fail("attached rights", rights);
}

static void close_channel(const struct Channel *channel) {
    if (channel->mapping)
        unmap(channel->mapping, channel->bytes);
    if (channel->handle)
        close_handle(channel->handle);
}

static uint32_t word(uint32_t sequence, uint32_t index, int reply) {
    uint32_t value = sequence * UINT32_C(2654435761) + index * UINT32_C(17);
    return reply ? value ^ UINT32_C(0xa5a5a5a5) : value;
}

static size_t chunk_size(size_t remaining) {
    return remaining < CHUNK_BYTES ? remaining : CHUNK_BYTES;
}

static void send_page(const struct Channel *channel, uint32_t *words, uint32_t sequence, int reply) {
    long handle = channel->handle;
    if (channel->transport == FRESH)
        handle = call3(SYS_HANDLE_CREATE_SHARED, channel->bytes, 0, 0);
    if (channel->transport == FRESH || channel->transport == REMAP)
        words = map_handle(handle, channel->bytes);
    if (channel->transport == SHARED)
        words = channel->mapping;
    volatile uint32_t *output = words;
    for (uint32_t i = 0; i < channel->bytes / sizeof *words; ++i)
        output[i] = word(sequence, i, reply);

    switch (channel->transport) {
    case FRESH: {
        uint32_t packet[] = {0, sequence};
        unmap(words, channel->bytes);
        attach(channel->peer, handle, READ_MAP, packet, sizeof packet);
        close_handle(handle);
        break;
    }
    case REMAP:
        unmap(words, channel->bytes);
        /* fall through */
    case SHARED:
        send_word(channel->peer, sequence);
        break;
    case INLINE:
        for (size_t offset = 0; offset < channel->bytes; offset += CHUNK_BYTES)
            send(channel->peer, (uint8_t *)words + offset, chunk_size(channel->bytes - offset));
        break;
    }
}

static uint64_t receive_page(const struct Channel *channel, uint32_t *words, uint32_t sequence, int reply) {
    uint32_t received_handle = 0;
    switch (channel->transport) {
    case FRESH: {
        uint32_t packet[2];
        receive(channel->peer, packet, sizeof packet, &received_handle);
        if (packet[0] != received_handle || packet[1] != sequence)
            fail("attachment identity or sequence", packet[1]);
        if (!sequence)
            verify_rights(received_handle, READ_MAP);
        words = map_handle(received_handle, channel->bytes);
        break;
    }
    case REMAP:
        expect_word(channel->peer, sequence);
        words = map_handle(channel->handle, channel->bytes);
        break;
    case SHARED:
        expect_word(channel->peer, sequence);
        words = channel->mapping;
        break;
    case INLINE:
        for (size_t offset = 0; offset < channel->bytes; offset += CHUNK_BYTES)
            receive(channel->peer, (uint8_t *)words + offset, chunk_size(channel->bytes - offset), NULL);
        break;
    }
    const volatile uint32_t *input = words;
    uint64_t checksum = 0;
    for (uint32_t i = 0; i < channel->bytes / sizeof *words; ++i) {
        uint32_t value = input[i];
        if (value != word(sequence, i, reply))
            fail("page data", i);
        checksum += value;
    }
    if (channel->transport == FRESH || channel->transport == REMAP)
        unmap(words, channel->bytes);
    if (received_handle)
        close_handle(received_handle);
    return checksum;
}

static int reuses_handle(enum Transport transport) {
    return transport == SHARED || transport == REMAP;
}

static uint32_t *inline_buffer(const struct Channel *channel) {
    if (channel->transport != INLINE)
        return NULL;
    if (channel->bytes > INLINE_MAX)
        fail("inline payload size", channel->bytes);
    uint32_t *buffer = malloc(channel->bytes);
    if (!buffer)
        fail("allocate inline buffer", -1);
    return buffer;
}

static int worker(struct Channel channel) {
    uint32_t *local = inline_buffer(&channel);
    if (channel.transport != INLINE)
        enable_attachments();
    if (reuses_handle(channel.transport)) {
        uint32_t packet = 0, handle = 0;
        send_word(channel.peer, READY);
        receive(channel.peer, &packet, sizeof packet, &handle);
        if (packet != handle)
            fail("attached handle", packet);
        verify_rights(handle, READ_MAP | DUNIT_RIGHT_WRITE);
        channel.handle = handle;
        if (channel.transport == SHARED)
            channel.mapping = map_handle(handle, channel.bytes);
    }
    send_word(channel.peer, READY);
    for (uint32_t sequence = 0; sequence < TRIALS * ROUNDS; ++sequence) {
        receive_page(&channel, local, sequence, 0);
        send_page(&channel, local, sequence, 1);
    }
    close_channel(&channel);
    free(local);
    return 0;
}

static enum Transport mode(const char *name) {
    if (!strcmp(name, "inline"))
        return INLINE;
    if (!strcmp(name, "shared"))
        return SHARED;
    if (!strcmp(name, "remap"))
        return REMAP;
    if (!strcmp(name, "fresh"))
        return FRESH;
    fail("mode", -1);
    return INLINE;
}

static size_t payload_size(const char *argument) {
    char *end;
    unsigned long size = strtoul(argument, &end, 10);
    if (*end || !size || size > SHARED_MAX || size % sizeof(uint32_t))
        fail("payload size", -1);
    return size;
}

static void write_record(const char *record, size_t capacity, int len) {
    if (len < 0 || (size_t)len >= capacity || write(1, record, len) != len)
        fail("report", len);
}

static void report(unsigned trial, size_t payload, uint64_t elapsed, uint64_t checksum) {
    char record[192];
    int len = snprintf(record, sizeof record,
        "[IPC-COPY-BENCH] {\"trial\":%u,\"ns\":%llu,\"rounds\":%u,\"bytes\":%u,\"checksum\":%llu}\n",
        trial, (unsigned long long)elapsed, (unsigned)ROUNDS, (unsigned)(2 * ROUNDS * payload),
        (unsigned long long)checksum);
    write_record(record, sizeof record, len);
}

int main(int argc, char **argv) {
    if (argc == 5 && !strcmp(argv[1], "worker"))
        return worker((struct Channel) {
            .peer = (uint32_t)strtoul(argv[3], NULL, 10),
            .transport = mode(argv[2]),
            .bytes = payload_size(argv[4]),
        });
    if (argc < 2 || argc > 4)
        fail("arguments", argc);
    int profile = argc > 2 && !strcmp(argv[argc - 1], "profile");
    int size_arg = argc - profile;
    if (size_arg > 3)
        fail("arguments", argc);
    struct Channel channel = {
        .transport = mode(argv[1]),
        .bytes = size_arg == 3 ? payload_size(argv[2]) : PAGE_BYTES,
    };
    uint32_t *local = inline_buffer(&channel);
    if (channel.transport == FRESH)
        enable_attachments();
    char parent[24], size_text[24];
    snprintf(parent, sizeof parent, "%u", (unsigned)getpid());
    snprintf(size_text, sizeof size_text, "%u", (unsigned)channel.bytes);
    char *args[] = {"/tmp/ipc-copy", "worker", argv[1], parent, size_text, NULL};
    pid_t peer;
    int error = posix_spawn(&peer, args[0], NULL, NULL, args, environ);
    if (error)
        fail("spawn", error);
    channel.peer = peer;

    if (reuses_handle(channel.transport)) {
        expect_word(peer, READY);
        channel.handle = call3(SYS_HANDLE_CREATE_SHARED, channel.bytes, 0, 0);
        if (channel.handle <= 0)
            fail("create shared handle", channel.handle);
        if (channel.transport == SHARED)
            channel.mapping = map_handle(channel.handle, channel.bytes);
        uint32_t field = 0;
        attach(peer, channel.handle, READ_MAP | DUNIT_RIGHT_WRITE, &field, sizeof field);
    }
    expect_word(peer, READY);
    if (profile && call3(SYS_DEBUG_LOG, 9, 0, 0))
        fail("begin profile", -1);
    for (unsigned trial = 0; trial < TRIALS; ++trial) {
        uint64_t start = now(), checksum = 0;
        for (uint32_t i = 0; i < ROUNDS; ++i) {
            uint32_t sequence = trial * ROUNDS + i;
            send_page(&channel, local, sequence, 0);
            checksum += receive_page(&channel, local, sequence, 1);
        }
        report(trial, channel.bytes, now() - start, checksum);
    }
    int status = 0;
    if (waitpid(peer, &status, 0) != peer || !WIFEXITED(status) || WEXITSTATUS(status))
        fail("worker exit", status);
    if (profile && call3(SYS_DEBUG_LOG, 8, 0, 0))
        fail("report profile", -1);
    close_channel(&channel);
    free(local);
    if (channel.bytes > PAGE_BYTES && call3(SYS_DEBUG_LOG, 10, 0, 0))
        fail("report RSS after mapping cleanup", -1);
    char record[96];
    int len = snprintf(record, sizeof record, "[IPC-COPY-BENCH] mode=%s profile=%d all checks passed\n",
                       argv[1], profile);
    write_record(record, sizeof record, len);
    return 0;
}
