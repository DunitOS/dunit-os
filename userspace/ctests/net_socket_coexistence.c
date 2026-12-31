/* Native, unprivileged dual-family socket fixture. No NIC, no external traffic. */
#define _GNU_SOURCE
#include <dunit/posix-sockets.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>

#define CHECK(x) do { if (!(x)) { char b[192]; int n=snprintf(b,sizeof b,"SOCKET_COEX_FAIL line=%d errno=%d\n",__LINE__,errno); if (n>0 && (size_t)n<sizeof b) (void)write(1,b,(size_t)n); return 1; } } while (0)
#define MARK(s) do { static const char m[]=s "\n"; CHECK(write(1,m,sizeof m-1)==sizeof m-1); } while (0)

int main(void)
{
    int pair[2], value=-1;
    struct sockaddr_un addr;
    socklen_t len=sizeof value;
    char buf[32];
    struct iovec vecs[2]={{.iov_base=(void*)"XY",.iov_len=2},{.iov_base=(void*)"Z",.iov_len=1}};
    struct msghdr msg={.msg_iov=vecs,.msg_iovlen=2};
    CHECK(dunit_socket_use_grant(0)==0);
    CHECK(socket(AF_INET,SOCK_STREAM,0)==-1 && errno==EACCES);
    CHECK(socket(AF_INET6,SOCK_STREAM,0)==-1 && errno==EACCES);
    CHECK(socketpair(AF_UNIX,SOCK_SEQPACKET|SOCK_CLOEXEC|SOCK_NONBLOCK,0,pair)==0);
    CHECK((fcntl(pair[0],F_GETFL)&O_NONBLOCK)!=0);
    CHECK(getsockopt(pair[0],SOL_SOCKET,SO_TYPE,&value,&len)==0 && value==SOCK_SEQPACKET);
    len=sizeof value;
    CHECK(getsockopt(pair[0],SOL_SOCKET,SO_DOMAIN,&value,&len)==0 && value==AF_UNIX);
    len=sizeof addr;
    CHECK(getsockname(pair[0],(struct sockaddr*)&addr,&len)==0 && addr.sun_family==AF_UNIX);
    len=sizeof addr;
    CHECK(getpeername(pair[0],(struct sockaddr*)&addr,&len)==0 && addr.sun_family==AF_UNIX);
    CHECK(send(pair[0],"first",5,MSG_DONTWAIT)==5);
    CHECK(sendto(pair[0],"next",4,MSG_DONTWAIT,NULL,0)==4);
    CHECK(sendmsg(pair[0],&msg,MSG_DONTWAIT)==3);
    CHECK(recv(pair[1],buf,sizeof buf,MSG_DONTWAIT)==5 && !memcmp(buf,"first",5));
    CHECK(recvfrom(pair[1],buf,sizeof buf,MSG_DONTWAIT,NULL,NULL)==4 && !memcmp(buf,"next",4));
    struct iovec readvec={.iov_base=buf,.iov_len=sizeof buf};
    struct msghdr readmsg={.msg_iov=&readvec,.msg_iovlen=1};
    CHECK(recvmsg(pair[1],&readmsg,MSG_DONTWAIT)==3 && !memcmp(buf,"XYZ",3));
    CHECK(recv(pair[1],buf,sizeof buf,MSG_DONTWAIT)==-1 && errno==EAGAIN);
    len=sizeof value;
    CHECK(getsockopt(STDOUT_FILENO,SOL_SOCKET,SO_TYPE,&value,&len)==-1 && errno==ENOTSOCK);
    CHECK(close(pair[0])==0);
    CHECK(recv(pair[1],buf,sizeof buf,MSG_DONTWAIT)==0);
    CHECK(close(pair[1])==0);
    MARK("SOCKET_COEX_PASS native AF_UNIX metadata framing EOF; IPv4/IPv6 grant denied");
    return 0;
}
