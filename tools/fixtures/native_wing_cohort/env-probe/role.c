/* Genuine static child of actual ordinary env probe (no grant delivery). */
#define _GNU_SOURCE
#include <dunit/posix-sockets.h>
#include <sys/socket.h>
#include <sys/syscall.h>
#include <dunit/syscall.h>
#include <fcntl.h>
#include <poll.h>
#include <errno.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#define CHECK(x) do { if(!(x)){char t[128];int n=snprintf(t,sizeof t,"WING_ENV_FAIL child line=%d errno=%d\n",__LINE__,errno);if(n>0&&(size_t)n<sizeof t)(void)write(1,t,(size_t)n);return 1;} }while(0)
static int typed(int fd){int t=0;socklen_t n=sizeof t;return getsockopt(fd,SOL_SOCKET,SO_TYPE,&t,&n)==0&&t==SOCK_SEQPACKET;}
int main(int argc,char **argv,char **environ)
{
    CHECK(syscall(SYS_ABI_QUERY,3L,1L,0L,0L,0L,0L)==1);
    int ui=argc==2&&!strcmp(argv[1],"--dunit-private-cohort");
    int web=argc==4&&!strcmp(argv[1],"101")&&!strcmp(argv[2],"20")&&!strcmp(argv[3],"102");
    int net=argc==4&&!strcmp(argv[1],"102")&&!strcmp(argv[2],"20")&&!strcmp(argv[3],"101");
    CHECK(ui+web+net==1&&typed(20)&&typed(21));
    if(ui) CHECK(typed(22)); else CHECK(fcntl(22,F_GETFD)==-1&&errno==EBADF);
    struct pollfd p={20,POLLIN,0};uint32_t supervisor=0;
    CHECK(poll(&p,1,10000)>0&&read(20,&supervisor,sizeof supervisor)==sizeof supervisor&&supervisor!=0);
    char sender[64];CHECK(snprintf(sender,sizeof sender,"DUNIT_NET_SUPERVISOR=%u",supervisor)>0);
    const char *exact[]={"DUNIT_NET_ROOT=",net?sender:"DUNIT_NET_SUPERVISOR=",net?"DUNIT_NET_COUNT=1":"DUNIT_NET_COUNT=","GIO_MODULE_DIR=/system/boot-services/wing-trust/no-dynamic-modules"};
    unsigned pos=0;for(;environ[pos];++pos){CHECK(pos<(net?4u:3u)&&!strcmp(environ[pos],exact[pos]));}
    CHECK(pos==(net?4u:3u));
    CHECK(dunit_socket_use_grant(0)==0&&socket(AF_INET,SOCK_STREAM,0)==-1&&errno==EACCES);
    CHECK(socket(AF_INET6,SOCK_STREAM,0)==-1&&errno==EACCES);
    const char *m=ui?"WING_ENV UI exact whitelist no grant\n":web?"WING_ENV Web exact whitelist no grant\n":"WING_ENV Network exact whitelist actual parent PID no grant\n";
    CHECK(write(1,m,strlen(m))==(ssize_t)strlen(m));return 0;
}
