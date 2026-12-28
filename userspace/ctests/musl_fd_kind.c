/* A disposable ordinary boot-service fixture. The existing supervisor grants
 * only the already-configured local network scope. No connect, bind, listen,
 * send or DNS is performed; QEMU is on an isolated guest-only hub with no
 * host or public network backend. */
#define _GNU_SOURCE
#include <dunit/abi_query.h>
#include <dunit/workspace.h>
#include <dunit/posix-sockets.h>
#include <dunit/socket.h>
#include <stdint.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <poll.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>

static void check(int ok,const char *label) {
    if (!ok) {
        printf("[FD-KIND-FAIL] %s errno=%d\n", label, errno);
        exit(1);
    }
}
static long kind(unsigned long fd) {
    return syscall(SYS_ABI_QUERY, DUNIT_ABI_QUERY_DESCRIPTOR_KIND_V1, fd, 0L,0L,0L,0L);
}
static uint64_t now_ms(void) {
    struct timespec t;
    check(clock_gettime(CLOCK_MONOTONIC,&t)==0,"clock");
    return (uint64_t)t.tv_sec*1000 + t.tv_nsec/1000000;
}
static uint32_t receive_grant(void) {
    const char *text=getenv("DUNIT_NET_SUPERVISOR");
    char *end=NULL;
    check(text && *text,"fixture supervisor");
    unsigned long parent=strtoul(text,&end,10);
    check(end && !*end && parent>0 && parent<=UINT32_MAX,"supervisor identity");
    uint64_t start=now_ms();
    while (now_ms()-start<10000) {
        uint8_t bytes[256];
        uint32_t sender=0,attachment=0;
        long n=syscall(SYS_IPC_RECEIVE_HANDLE, (long)bytes, (long)sizeof bytes,
                       (long)&sender, (long)&attachment, 0L,0L);
        if(n<0 && (errno==EAGAIN || errno==EINTR)) {
            (void)poll(NULL,0,20);
            continue;
        }
        check(n>=0,"receive supervisor packet");
        if(attachment) {
            check(syscall(SYS_HANDLE_CLOSE,(long)attachment,0L,0L,0L,0L,0L)==0,"retire attachment");
            continue;
        }
        if(sender==parent && n==4) {
            uint32_t g=bytes[0] | ((uint32_t)bytes[1]<<8) |
                       ((uint32_t)bytes[2]<<16) | ((uint32_t)bytes[3]<<24);
            check(g!=0 && dunit_socket_use_grant(g)==0,"existing ordinary scope");
            return g;
        }
    }
    check(0,"grant timeout");
    return 0;
}
int main(void) {
    check(syscall(SYS_ABI_QUERY,DUNIT_ABI_QUERY_PROCESS_LAUNCH,DUNIT_PROCESS_LAUNCH_VERSION_V1)
        == DUNIT_PROCESS_LAUNCH_ORDINARY,"ordinary fixture");
    /* Existing direct helper fixture explicitly dup2s a real command file
     * to stdin. Classify the actual binding, never infer from fd number. */
    check(kind(0)==DUNIT_DESCRIPTOR_KIND_REGULAR,"stdin regular binding");
    check(kind(1)==DUNIT_DESCRIPTOR_KIND_STANDARD_STREAM,"stdout stream");
    int vfs=open("/system/libexec/git-remote-https",O_RDONLY);
    check(vfs>=0 && kind(vfs)==DUNIT_DESCRIPTOR_KIND_REGULAR,"actual archive regular file");
    struct {uint32_t type,pad;uint64_t bytes;} stat={0};
    check(syscall(SYS_FSTAT,vfs,&stat)==0 && stat.type==1 && stat.pad==0 && stat.bytes>0,
          "unchanged legacy Fstat wire");
    int p[2];
    check(pipe(p)==0 && kind(p[0])==DUNIT_DESCRIPTOR_KIND_PIPE &&
          kind(p[1])==DUNIT_DESCRIPTOR_KIND_PIPE,"actual native pipe");
    check(dup2(p[0],0)==0 && kind(0)==DUNIT_DESCRIPTOR_KIND_PIPE,"stdin rebound to real pipe");
    check(write(p[1],"k",1)==1,"pipe data");
    char x=0;
    check(read(0,&x,1)==1 && x=='k',"stdin pipe bytes");
    int alias=dup(p[0]);
    check(alias>=0 && kind(alias)==DUNIT_DESCRIPTOR_KIND_PIPE,"pipe alias kind");
    check(dup2(vfs,alias)==alias && kind(alias)==DUNIT_DESCRIPTOR_KIND_REGULAR,"dup2 installed regular binding");
    check(close(alias)==0 && kind(alias)==-1 && errno==EBADF,"closed alias");
    check(close(vfs)==0 && close(p[0])==0 && close(p[1])==0 && close(0)==0,"close local FDs");
    check(kind(1UL<<32)==-1 && errno==EBADF,"invalid numeric FD");
    check(syscall(SYS_WORKSPACE_OP,DUNIT_WORKSPACE_ADMIT,0L,0L,0L,0L,0L)==0,"private workspace");
    static const char name[]="fd-kind";
    int managed=syscall(SYS_WORKSPACE_OP,DUNIT_WORKSPACE_OPEN,name,sizeof name-1,3|4|32,0600,0L);
    check(managed>=0 && kind(managed)==DUNIT_DESCRIPTOR_KIND_REGULAR,"actual private regular lease");
    check(syscall(SYS_FSTAT,managed,&stat)==-1 && errno==EINVAL,"legacy Fstat unchanged for private target");
    check(close(managed)==0,"close managed FD");
    printf("[FD-KIND-LOCAL] pipe, regular, standard stream and workspace kinds exact\n");

    /* Open an ordinary socket under the existing fixture grant. No actual
     * network operation is attempted; the existing netd fixture runs only
     * on an isolated guest-only hub. */
    uint32_t grant=receive_grant();
    const struct dunit_socket_options opts={.version=DUNIT_SOCKET_VERSION_V2};
    int sock;
    uint64_t deadline=now_ms()+10000;
    do {
        sock=syscall(SYS_NET_SOCKET_OPEN,(long)grant,(long)DUNIT_SOCKET_PROTO_TCP,
                     (long)&opts,(long)sizeof opts,0L,0L);
        if(sock>=0) break;
        check(errno==EPIPE || errno==EAGAIN,"socket service startup");
        (void)poll(NULL,0,20);
    } while(now_ms()<deadline);
    check(sock>=0 && kind(sock)==DUNIT_DESCRIPTOR_KIND_SOCKET,"actual socket descriptor");
    int second=syscall(SYS_DUP,(long)sock,-1L,0L,0L,0L,0L);
    check(second>=0 && kind(second)==DUNIT_DESCRIPTOR_KIND_SOCKET && syscall(SYS_CLOSE,(long)sock)==0 &&
          kind(second)==DUNIT_DESCRIPTOR_KIND_SOCKET && syscall(SYS_CLOSE,(long)second)==0,"socket alias lifetime");
    check(kind(second)==-1 && errno==EBADF,"retired socket binding");
    check(dunit_socket_use_grant(0)==0 && syscall(SYS_HANDLE_CLOSE,(long)grant,0L,0L,0L,0L,0L)==0,
          "release existing grant");
    printf("[FD-KIND-PASS] actual unconnected socket kind, no socket connection or traffic\n");
    return 0;
}
