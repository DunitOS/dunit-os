/* Bounded native IPC control; no WebKit renderer or displayed-page claim. */
#define _GNU_SOURCE
#include <dunit/syscall.h>
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <spawn.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/wait.h>
#include <unistd.h>
#define WIDTH 960u
#define HEIGHT 400u
#define BYTES (WIDTH * HEIGHT * 4u)
#define CHUNK 65536u
#define SLOTS 8u
#define NCHUNKS ((BYTES + CHUNK - 1u) / CHUNK)
#define CHECK(x) do { if (!(x)) { fprintf(stderr, "FRAME_IPC_FAIL line=%d errno=%d\n", __LINE__, errno); return 1; } } while (0)
#define MARK(s) do { static const char text[] = s "\n"; CHECK(write(1, text, sizeof text - 1u) == (ssize_t)(sizeof text - 1u)); } while (0)
struct Chunk { uint32_t generation, offset, length, total, width, height; };
_Static_assert(sizeof(struct Chunk) == 24, "fixed test-local metadata");
extern char **environ;
static unsigned char pixel(uint32_t generation, size_t index) {
    return (unsigned char)((index * 17u + (index >> 11u) + generation * 31u) % 251u);
}
static long packet(long op, int fd, void *data, size_t len, long attachment) {
    return syscall(SYS_LOCAL_PACKET_OP, op, (long)fd, (long)data, (long)len, 0L, attachment);
}
static long sealed(const void *src, size_t len) {
    return syscall(SYS_SEALED_BUFFER_OP, 0L, (long)src, (long)len, 0L, 0L, 0L);
}
static long sealed_size(int fd) {
    return syscall(SYS_SEALED_BUFFER_OP, 1L, (long)fd, 0L, 0L, 0L, 0L);
}
static int wait_ready(int fd, short events) {
    struct pollfd p = {.fd = fd, .events = events};
    int n = poll(&p, 1, 20000);
    return n == 1 && (p.revents & events) && !(p.revents & (POLLERR | POLLNVAL));
}
static long send_chunk(int fd, uint32_t gen, uint32_t index, int expect_full) {
    unsigned char *src = malloc(CHUNK);
    if (!src) return -1;
    struct Chunk h = {.generation=gen, .offset=index*CHUNK, .total=BYTES, .width=WIDTH, .height=HEIGHT};
    h.length = BYTES - h.offset < CHUNK ? BYTES - h.offset : CHUNK;
    for (uint32_t i=0;i<h.length;i++) src[i] = pixel(gen,h.offset+i);
    long attachment = sealed(src,h.length);
    if (attachment < 0) {free(src); return -1;}
    memset(src,0,h.length); free(src); /* source mutation cannot affect the sealed snapshot */
    long n = packet(3,fd,&h,sizeof h,attachment);
    if (expect_full) {
        int ok = n == -1 && errno == EAGAIN;
        close((int)attachment);
        return ok ? 0 : -1;
    }
    if (n == -1 && errno == EAGAIN) {
        if (!wait_ready(fd,POLLOUT)) {close((int)attachment); return -1;}
        n = packet(3,fd,&h,sizeof h,attachment);
    }
    if (close((int)attachment) != 0) return -1;
    return n;
}
static int child(void) {
    unsigned char *frame = malloc(BYTES);
    CHECK(frame != NULL);
    for (uint32_t gen=1;gen<=2;gen++) {
        memset(frame,0xff,BYTES);
        uint32_t expected_offset=0;
        for (uint32_t i=0;i<NCHUNKS;i++) {
            struct Chunk h;
            uint32_t fd=UINT32_MAX;
            CHECK(wait_ready(10,POLLIN));
            CHECK(packet(4,10,&h,sizeof h,(long)&fd)==sizeof h && fd!=UINT32_MAX);
            uint32_t want = BYTES - expected_offset < CHUNK ? BYTES - expected_offset : CHUNK;
            CHECK(h.generation==gen && h.offset==expected_offset && h.length==want && h.total==BYTES && h.width==WIDTH && h.height==HEIGHT);
            CHECK(sealed_size((int)fd)==want && fcntl((int)fd,F_GETFD)==FD_CLOEXEC);
            void *map=mmap(NULL,want,PROT_READ,MAP_SHARED,(int)fd,0);
            CHECK(map!=MAP_FAILED && close((int)fd)==0);
            memcpy(frame+expected_offset,map,want);
            CHECK(munmap(map,want)==0);
            expected_offset+=want;
        }
        CHECK(expected_offset==BYTES);
        /* Commit/ack only after the entire ordered generation is validated. */
        for (size_t j=0;j<BYTES;j++) CHECK(frame[j]==pixel(gen,j));
        CHECK(write(10,&gen,sizeof gen)==sizeof gen);
    }
    free(frame);
    MARK("FRAME_IPC_CHILD_PASS two complete 960x400 immutable generations");
    CHECK(close(10)==0);
    return 0;
}
int main(int argc,char **argv) {
    (void)argv;
    if(argc>1) return child();
    int p[2];
    CHECK(socketpair(AF_UNIX,SOCK_SEQPACKET|SOCK_NONBLOCK|SOCK_CLOEXEC,0,p)==0);
    CHECK(p[0]!=10 && p[1]!=10);
    for (uint32_t i=0;i<SLOTS;i++) CHECK(send_chunk(p[0],1,i,0)==sizeof(struct Chunk));
    /* Receiver not yet spawned: the ninth attachment must honestly fail. */
    CHECK(send_chunk(p[0],1,SLOTS,1)==0);
    MARK("FRAME_IPC_BACKPRESSURE_PASS eight queued attachments, ninth EAGAIN");
    posix_spawn_file_actions_t actions;
    CHECK(posix_spawn_file_actions_init(&actions)==0);
    CHECK(posix_spawn_file_actions_adddup2(&actions,p[1],10)==0);
    char *args[]={"/app/large_frame_transport","child",NULL};
    pid_t pid; int status;
    CHECK(posix_spawn(&pid,args[0],&actions,NULL,args,environ)==0);
    CHECK(posix_spawn_file_actions_destroy(&actions)==0 && close(p[1])==0);
    for (uint32_t gen=1;gen<=2;gen++) {
        for (uint32_t i=gen==1?SLOTS:0;i<NCHUNKS;i++) CHECK(send_chunk(p[0],gen,i,0)==sizeof(struct Chunk));
        CHECK(wait_ready(p[0],POLLIN));
        uint32_t ack=0;
        CHECK(read(p[0],&ack,sizeof ack)==sizeof ack && ack==gen);
    }
    CHECK(waitpid(pid,&status,0)==pid && WIFEXITED(status) && WEXITSTATUS(status)==0);
    CHECK(close(p[0])==0);
    MARK("FRAME_IPC_PASS two 1536000-byte generations, verified contents, bounded queue");
    return 0;
}
