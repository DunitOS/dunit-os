#include <dunit/syscall.h>
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <spawn.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

extern char **environ;
#define CHECK(x) do { if (!(x)) { fprintf(stderr, "[LOCAL-PAIR] FAIL line=%d errno=%d\n", __LINE__, errno); return 1; } } while (0)

static long raw6(long number, long a, long b, long c, long d, long e, long f)
{
    register long r10 __asm__("r10") = d;
    register long r8 __asm__("r8") = e;
    register long r9 __asm__("r9") = f;
    __asm__ volatile("syscall" : "+a"(number) : "D"(a), "S"(b), "d"(c), "r"(r10), "r"(r8), "r"(r9) : "rcx", "r11", "memory");
    return number;
}
static long pair(uint32_t fds[2], unsigned flags) {
    return raw6(SYS_LOCAL_SOCKET_PAIR, flags, (long)(uintptr_t)fds, 0, 0, 0, 0);
}
static int wait_child(pid_t pid) {
    int st;
    return waitpid(pid, &st, 0) == pid && WIFEXITED(st) && WEXITSTATUS(st) == 0;
}
static int readable(int fd) {
    struct pollfd p = {fd, POLLIN, 0};
    return poll(&p, 1, 5000) == 1 && (p.revents & (POLLIN|POLLHUP));
}
static void fill(unsigned char *data, size_t count) {
    for (size_t i = 0; i < count; ++i) data[i] = (unsigned char)(i * 31 + 17);
}
static int child(int argc, char **argv) {
    CHECK(argc == 4);
    int a = atoi(argv[2]), b = atoi(argv[3]);
    CHECK(fcntl(a, F_GETFD) == -1 && errno == EBADF);
    if (!strcmp(argv[1], "absent")) {
        CHECK(fcntl(b, F_GETFD) == -1 && errno == EBADF);
        CHECK(fcntl(10, F_GETFD) == -1 && errno == EBADF);
        puts("[LOCAL-PAIR] no ambient spawn inheritance PASS");
        return 0;
    }
    int selected;
    if (!strcmp(argv[1], "explicit")) {
        selected = 10;
        CHECK(fcntl(b, F_GETFD) == -1 && errno == EBADF);
    } else {
        CHECK(!strcmp(argv[1], "same"));
        selected = b;
        CHECK(fcntl(10, F_GETFD) == -1 && errno == EBADF);
    }
    CHECK(fcntl(selected, F_GETFD) == 0);
    CHECK(fcntl(selected, F_GETFL) & O_NONBLOCK);
    unsigned char data[4096], expect[4096];
    fill(expect, sizeof expect);
    CHECK(readable(selected)); CHECK(read(selected, data, sizeof data) == sizeof data);
    CHECK(!memcmp(data, expect, sizeof data));
    CHECK(write(selected, "child", 5) == 5); CHECK(close(selected) == 0);
    puts(selected == b ? "[LOCAL-PAIR] explicit same-slot child endpoint PASS" : "[LOCAL-PAIR] explicit child endpoint PASS");
    return 0;
}
int main(int argc, char **argv) {
    if (argc > 1) return child(argc, argv);
    uint32_t f[2] = {UINT32_MAX, UINT32_MAX};
    CHECK(pair(f, 0) == -EINVAL && f[0] == UINT32_MAX && f[1] == UINT32_MAX);
    CHECK(raw6(SYS_LOCAL_SOCKET_PAIR, 192, (long)(uintptr_t)f, 1, 0, 0, 0) == -EINVAL);
    CHECK(pair(NULL, 192) == -EFAULT);
    CHECK(pair(f, 192) == 0 && f[0] != f[1] && f[0] != 10 && f[1] != 10);
    int a = (int)f[0], b = (int)f[1];
    CHECK(fcntl(a, F_GETFD) == FD_CLOEXEC && fcntl(b, F_GETFD) == FD_CLOEXEC);
    CHECK((fcntl(a, F_GETFL) & (O_ACCMODE|O_NONBLOCK)) == (O_RDWR|O_NONBLOCK));
    CHECK(fcntl(a, F_SETFL, O_NONBLOCK) == 0);
    CHECK(fcntl(a, F_SETFL, O_NONBLOCK) == 0);
    CHECK(fcntl(a, F_SETFL, 0) == -1 && errno == EOPNOTSUPP);
    unsigned char data[4096], input[4096];
    fill(input, sizeof input);
    CHECK(read(a, data, sizeof data) == -1 && errno == EAGAIN);
    struct pollfd p = {a, POLLIN|POLLOUT, 0};
    CHECK(poll(&p, 1, 0) == 1 && p.revents == POLLOUT);
    CHECK(write(b, input, sizeof input) == sizeof input);
    CHECK(write(b, "x", 1) == 1);
    CHECK(readable(a));
    memset(data, 0xa5, sizeof data);
    CHECK(read(a, data, sizeof data-1) == -1 && errno == EMSGSIZE && data[0] == 0xa5);
    CHECK(raw6(SYS_READ, a, 0, sizeof data, 0, 0, 0) == -EFAULT);
    CHECK(read(a, data, sizeof data) == sizeof data && !memcmp(input, data, sizeof input));
    CHECK(read(a, data, sizeof data) == 1 && data[0] == 'x');
    for (unsigned i=0; i<8; ++i) CHECK(write(a, &i, sizeof i) == sizeof i);
    CHECK(write(a, "y", 1) == -1 && errno == EAGAIN);
    p.fd=a; p.events=POLLOUT; CHECK(poll(&p,1,0) == 0);
    for (unsigned i=0; i<8; ++i) {
        unsigned got=0; CHECK(read(b, &got, sizeof got) == sizeof got && got == i);
    }
    CHECK(poll(&p,1,0) == 1 && (p.revents & POLLOUT));
    CHECK(raw6(SYS_IPC_SEND_FD, getpid(), (long)(uintptr_t)&f[0], 1, (long)(uintptr_t)"x", 1, 0) == -EOPNOTSUPP);
    puts("[LOCAL-PAIR] bounded atomic packets and legacy export refusal PASS");
    CHECK(fcntl(a, F_SETFD, 0) == 0 && fcntl(b, F_SETFD, 0) == 0);
    char sa[16], sb[16]; snprintf(sa,sizeof sa,"%d",a); snprintf(sb,sizeof sb,"%d",b);
    char *args[]={"local_packet_pair","absent",sa,sb,NULL};
    pid_t pid;
    CHECK(posix_spawn(&pid,"/app/local_packet_pair",NULL,NULL,args,environ) == 0);
    CHECK(wait_child(pid));
    posix_spawn_file_actions_t actions;
    CHECK(posix_spawn_file_actions_init(&actions) == 0);
    CHECK(posix_spawn_file_actions_adddup2(&actions,b,10) == 0);
    args[1] = "explicit";
    CHECK(posix_spawn(&pid,"/app/local_packet_pair",&actions,NULL,args,environ) == 0);
    CHECK(posix_spawn_file_actions_destroy(&actions) == 0);
    CHECK(close(b) == 0);
    CHECK(write(a,input,sizeof input) == sizeof input);
    CHECK(readable(a)); CHECK(read(a,data,sizeof data) == 5 && !memcmp(data,"child",5));
    CHECK(wait_child(pid)); CHECK(readable(a)); CHECK(read(a,data,sizeof data) == 0);
    CHECK(write(a,"closed",6) == -1 && errno == EPIPE);
    CHECK(close(a) == 0);
    CHECK(pair(f,192) == 0); a=(int)f[0]; b=(int)f[1];
    CHECK(a != 10 && b != 10);
    snprintf(sa,sizeof sa,"%d",a); snprintf(sb,sizeof sb,"%d",b);
    CHECK(posix_spawn_file_actions_init(&actions) == 0);
    CHECK(posix_spawn_file_actions_adddup2(&actions,b,b) == 0);
    args[1] = "same";
    CHECK(posix_spawn(&pid,"/app/local_packet_pair",&actions,NULL,args,environ) == 0);
    CHECK(posix_spawn_file_actions_destroy(&actions) == 0);
    CHECK(close(b) == 0);
    CHECK(write(a,input,sizeof input) == sizeof input);
    CHECK(readable(a)); CHECK(read(a,data,sizeof data) == 5 && !memcmp(data,"child",5));
    CHECK(wait_child(pid)); CHECK(readable(a)); CHECK(read(a,data,sizeof data) == 0);
    CHECK(close(a) == 0);
    CHECK(pair(f,192) == 0); a=(int)f[0]; b=(int)f[1];
    int copied=dup(b); CHECK(copied >= 0 && close(b) == 0);
    CHECK(write(a,"dup",3) == 3); CHECK(readable(copied));
    CHECK(read(copied,data,sizeof data) == 3 && !memcmp(data,"dup",3));
    CHECK(close(copied) == 0); CHECK(readable(a)); CHECK(read(a,data,sizeof data) == 0);
    CHECK(close(a) == 0);
    puts("[LOCAL-PAIR] dup retains exactly its endpoint PASS");
    puts("[LOCAL-PAIR] native explicit spawn, peer EOF and EPIPE PASS");
    return 0;
}
