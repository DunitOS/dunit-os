/* Native auxiliary fixture for explicit DWM graceful retirement. Derived
 * from cohort-fixture.c, retaining its actual scope/peer checks. Not WebKit. */
#define _GNU_SOURCE
#include "cohort_protocol.h"
#include <dunit/posix-sockets.h>
#if WING_ROLE == 3
#include "dunit_net_bootstrap.h"
#endif
#include <dunit/rights.h>
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>
#ifndef WING_ROLE
#error select fixture role
#endif
#define UI 1
#define WEB 2
#define NET 3
#if WING_ROLE != WEB && WING_ROLE != NET
#error graceful fixture supports only actual auxiliary roles
#endif
#define CHECK(x) do{if(!(x)){char t[128];int n=snprintf(t,sizeof t,"WING_COHORT_FIXTURE_FAIL role=%d line=%d errno=%d\n",WING_ROLE,__LINE__,errno);if(n>0&&(size_t)n<sizeof t)(void)write(1,t,(size_t)n);return 1;}}while(0)
#define MARK(s) do{static const char m[]=s "\n";CHECK(write(1,m,sizeof m-1)==sizeof m-1);}while(0)
#if WING_ROLE == UI || WING_ROLE == NET
static void put16(unsigned char *b,uint16_t v){b[0]=(unsigned char)v;b[1]=(unsigned char)(v>>8);}
static void put64(unsigned char *b,uint64_t v){for(int i=0;i<8;i++){b[i]=(unsigned char)v;v>>=8;}}
#endif
#if WING_ROLE == UI
static uint16_t get16(const unsigned char *b){return (uint16_t)b[0]|(uint16_t)b[1]<<8;}
#ifndef NEGATIVE
static uint64_t get64(const unsigned char *b){uint64_t r=0;for(int i=7;i>=0;i--)r=(r<<8)|b[i];return r;}
#endif
static uint32_t get32(const unsigned char *b){return (uint32_t)b[0]|(uint32_t)b[1]<<8|(uint32_t)b[2]<<16|(uint32_t)b[3]<<24;}
#endif
static int raw_local(int fd){int t=0;socklen_t n=sizeof t;if(getsockopt(fd,SOL_SOCKET,SO_TYPE,&t,&n)||t!=SOCK_SEQPACKET)return 0;n=sizeof t;if(getsockopt(fd,SOL_SOCKET,SO_DOMAIN,&t,&n)||t!=AF_UNIX)return 0;return fcntl(fd,F_SETFD,FD_CLOEXEC)==0&&(fcntl(fd,F_GETFL)&O_NONBLOCK);}
static int read_packet(int fd,void *buf,size_t len){struct pollfd p={.fd=fd,.events=POLLIN};if(poll(&p,1,10000)<=0)return -1;return (int)read(fd,buf,len);}
#if WING_ROLE != UI || !defined(NEGATIVE)
static int equal_packet(int fd,const char *s){char b[64];size_t n=strlen(s);return read_packet(fd,b,sizeof b)==(int)n&&!memcmp(b,s,n);}
static int write_packet(int fd,const char *s){return write(fd,s,strlen(s))==(ssize_t)strlen(s);}
#endif
static int no_root(void){const char *v=getenv("DUNIT_NET_ROOT");return !v||!*v;}
#if WING_ROLE != NET
static int deny_network(void){return dunit_socket_use_grant(0)==0&&socket(AF_INET,SOCK_STREAM,0)==-1&&errno==EACCES&&socket(AF_INET6,SOCK_STREAM,0)==-1&&errno==EACCES;}
#endif
#if WING_ROLE == UI
static void frame(unsigned char b[WING_COHORT_PACKET_BYTES],uint16_t op,uint64_t w,uint64_t n){memset(b,0,WING_COHORT_PACKET_BYTES);memcpy(b,WING_COHORT_MAGIC,4);put16(b+4,WING_COHORT_VERSION);put16(b+6,op);put64(b+8,w);put64(b+16,n);}
#endif
static int exact_env(char **env)
{
    char sender[80];
#if WING_ROLE == NET
    const char *pid=getenv("DUNIT_NET_SUPERVISOR");uint32_t supervisor=0;
    if(!pid||dunit_curl_number(pid,&supervisor)!=0||!supervisor)return 0;
    if(snprintf(sender,sizeof sender,"DUNIT_NET_SUPERVISOR=%u",supervisor)<=0)return 0;
    const char *expected[]={"DUNIT_NET_ROOT=",sender,"DUNIT_NET_COUNT=1",
        "GIO_MODULE_DIR=/system/boot-services/wing-trust/no-dynamic-modules"};
#else
    (void)sender;
    const char *expected[]={"DUNIT_NET_ROOT=","DUNIT_NET_SUPERVISOR=","DUNIT_NET_COUNT="};
#endif
    size_t i=0;
    for(;env[i];++i)
        if(i>=sizeof expected/sizeof expected[0]||strcmp(env[i],expected[i]))return 0;
    return i==sizeof expected/sizeof expected[0];
}
int main(int argc,char **argv,char **env){
 CHECK(no_root()&&exact_env(env));
#if WING_ROLE == UI
 MARK("WING_COHORT_FIXTURE UI exact replacement environment");
#elif WING_ROLE == WEB
 MARK("WING_COHORT_FIXTURE WEB exact replacement environment");
#else
 MARK("WING_COHORT_FIXTURE NET exact replacement environment");
#endif
#if WING_ROLE == UI
 CHECK(argc==2&&!strcmp(argv[1],"--dunit-private-cohort"));
 CHECK(raw_local(WING_SUPERVISOR_FD)&&raw_local(WING_UI_WEB_FD)&&raw_local(WING_UI_NETWORK_FD));CHECK(deny_network());
 MARK("WING_COHORT_FIXTURE UI own three typed endpoints, network denied");
 unsigned char b[WING_COHORT_PACKET_BYTES];frame(b,WING_COHORT_SELECT,101,102);
#ifdef NEGATIVE
 b[WING_COHORT_WEB_PID_OFFSET]=1; /* caller-supplied PID forbidden */
#endif
 CHECK(write(WING_SUPERVISOR_FD,b,sizeof b)==sizeof b);
 CHECK(read_packet(WING_SUPERVISOR_FD,b,sizeof b)==sizeof b&&!memcmp(b,WING_COHORT_MAGIC,4)&&get16(b+4)==WING_COHORT_VERSION);
#ifdef NEGATIVE
 CHECK(get16(b+6)==WING_COHORT_RETIRED||get16(b+6)==WING_COHORT_FAILED);
 CHECK(get32(b+24)==0&&get32(b+28)==0&&get32(b+32)!=0);
 MARK("WING_COHORT_FIXTURE malformed selected PID denied; no child success");
 return 0;
#else
 CHECK(get16(b+6)==WING_COHORT_STARTED&&get64(b+8)==101&&get64(b+16)==102&&get32(b+24)&&get32(b+28)&&get32(b+24)!=get32(b+28)&&get32(b+32)==0&&get32(b+36)==0);
 CHECK(write_packet(WING_UI_WEB_FD,"UI-WEB")&&write_packet(WING_UI_NETWORK_FD,"UI-NET"));
 CHECK(equal_packet(WING_UI_WEB_FD,"WEB-UI")&&equal_packet(WING_UI_NETWORK_FD,"NET-UI"));
 MARK("WING_COHORT_FIXTURE UI actual selected auxiliary replies");
 frame(b,WING_COHORT_RETIRE,0,0);CHECK(write(WING_SUPERVISOR_FD,b,sizeof b)==sizeof b);
 CHECK(read_packet(WING_SUPERVISOR_FD,b,sizeof b)==sizeof b&&!memcmp(b,WING_COHORT_MAGIC,4)&&get16(b+6)==WING_COHORT_RETIRED&&get64(b+8)==101&&get64(b+16)==102&&get32(b+24)==0&&get32(b+28)==0&&get32(b+32)==0);
 MARK("WING_COHORT_FIXTURE UI observed real auxiliary reaping");return 0;
#endif
#elif WING_ROLE == WEB
 CHECK(argc==4&&!strcmp(argv[1],"101")&&!strcmp(argv[2],"20")&&!strcmp(argv[3],"102"));
 CHECK(raw_local(WING_CHILD_UI_FD)&&raw_local(WING_CHILD_DATA_FD));CHECK(fcntl(WING_UI_NETWORK_FD,F_GETFD)==-1&&errno==EBADF);CHECK(deny_network());
 MARK("WING_COHORT_FIXTURE WEB own two typed endpoints, network denied");
 char own[64],peer[64];CHECK(snprintf(own,sizeof own,"%s:%s",argv[1],argv[3])>0&&snprintf(peer,sizeof peer,"%s:%s",argv[3],argv[1])>0);
 CHECK(write_packet(WING_CHILD_DATA_FD,own)&&equal_packet(WING_CHILD_DATA_FD,peer));
 MARK("WING_COHORT_FIXTURE WEB actual selected peer identity");
 CHECK(equal_packet(WING_CHILD_UI_FD,"UI-WEB")&&write_packet(WING_CHILD_UI_FD,"WEB-UI"));
 MARK("WING_COHORT_FIXTURE WEB actual network peer framing");
#elif WING_ROLE == NET
 CHECK(argc==4&&!strcmp(argv[1],"102")&&!strcmp(argv[2],"20")&&!strcmp(argv[3],"101"));
 CHECK(raw_local(WING_CHILD_UI_FD)&&raw_local(WING_CHILD_DATA_FD));CHECK(fcntl(WING_UI_NETWORK_FD,F_GETFD)==-1&&errno==EBADF);
 uint32_t grant=0,supervisor=0;CHECK(dunit_curl_network(&grant)==0&&grant&&dunit_curl_number(getenv("DUNIT_NET_SUPERVISOR"),&supervisor)==0);
 CHECK(syscall(SYS_HANDLE_RIGHTS,(long)grant,0L,0L,0L,0L,0L)==DUNIT_RIGHT_NET_CONNECT);
 CHECK(socket(AF_INET,SOCK_DGRAM,0)==-1&&errno==EPERM);
 /* Actual existing scoped socket creation through stock netd if present. A
  * no-NIC developer image may have no live netd generation; report honestly. */
 uint64_t start=0,now=0;CHECK(dunit_curl_monotonic(&start)==0);
 int tcp;
 for(;;){
  tcp=socket(AF_INET,SOCK_STREAM|SOCK_NONBLOCK|SOCK_CLOEXEC,0);
  if(tcp>=0)break;
  CHECK(errno==EPIPE||errno==EAGAIN||errno==ENOENT);
  CHECK(dunit_curl_monotonic(&now)==0&&now>=start&&now-start<10000);
  /* Actually attempt the scoped socket until netd registers; the bounded
   * wait is retry backoff, not a declaration of readiness. */
  CHECK(poll(NULL,0,50)>=0||errno==EINTR);
 }
 CHECK(close(tcp)==0);MARK("WING_COHORT_FIXTURE NET actual TCP socket opened and closed");
 unsigned char ack[WING_NETWORK_ACK_BYTES]={0};memcpy(ack,WING_NETWORK_ACK_MAGIC,4);put16(ack+4,WING_COHORT_VERSION);put16(ack+6,WING_NETWORK_ACK_OP);put64(ack+8,102);
 CHECK(syscall(SYS_SEND_MESSAGE,(long)supervisor,(long)ack,(long)sizeof ack,0L,0L,0L)==(long)sizeof ack);
 MARK("WING_COHORT_FIXTURE NET actual scoped grant accepted, UDP denied, ACK sent");
 char own[64],peer[64];CHECK(snprintf(own,sizeof own,"%s:%s",argv[1],argv[3])>0&&snprintf(peer,sizeof peer,"%s:%s",argv[3],argv[1])>0);
 CHECK(equal_packet(WING_CHILD_DATA_FD,peer)&&write_packet(WING_CHILD_DATA_FD,own));
 MARK("WING_COHORT_FIXTURE NET actual selected peer identity");
 CHECK(equal_packet(WING_CHILD_UI_FD,"UI-NET")&&write_packet(WING_CHILD_UI_FD,"NET-UI"));
 MARK("WING_COHORT_FIXTURE NET actual web peer framing");
#else
#error unknown role
#endif
 /* Actual role-specific authenticated UI-control peer. Separate exact
  * prepare/ack then bounded shutdown; never treat EOF alone as success. */
 CHECK(equal_packet(WING_CHILD_UI_FD,"PREPARE")&&write_packet(WING_CHILD_UI_FD,"PREPARED"));
#if WING_ROLE == WEB
 MARK("WING_GRACE_FIXTURE WEB actual prepare accepted");
#else
 MARK("WING_GRACE_FIXTURE NET actual prepare accepted");
#endif
 CHECK(equal_packet(WING_CHILD_UI_FD,"SHUTDOWN"));
#if WING_ROLE == NET
 dunit_curl_close_grant(grant);
#endif
 CHECK(close(WING_CHILD_DATA_FD)==0&&close(WING_CHILD_UI_FD)==0);
#if WING_ROLE == WEB
 MARK("WING_GRACE_FIXTURE WEB actual direct shutdown; exit0");
#elif defined(NEGATIVE_NET_EXIT)
 MARK("WING_GRACE_FIXTURE NET actual direct shutdown; exit1 intentional negative");
 return 1;
#else
 MARK("WING_GRACE_FIXTURE NET actual direct shutdown; exit0");
#endif
 return 0;
}
