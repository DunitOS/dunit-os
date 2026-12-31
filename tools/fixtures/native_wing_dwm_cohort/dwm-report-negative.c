/* Deliberately malformed/late private DWM report, not a compositor and never
 * a release role. The real PID1 private gate must deny selection/grant. */
#define _GNU_SOURCE
#include <dunit/posix-sockets.h>
#include <dunit/abi_query.h>
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>
#ifndef DWM_NEGATIVE_MODE
#error select exact negative case
#endif
#define REPORT 33
#define CHECK(x) do { if (!(x)) { char b[128]; int n=snprintf(b,sizeof b,"WING_DWM_NEGATIVE_FAIL line=%d errno=%d\n",__LINE__,errno); if(n>0&&(size_t)n<sizeof b)(void)write(1,b,(size_t)n); return 1; } } while(0)
#define MARK(s) do{static const char m[]=s "\n";CHECK(write(1,m,sizeof m-1)==sizeof m-1);}while(0)
static void put32(unsigned char *b,uint32_t x){for(unsigned i=0;i<4;i++){b[i]=(unsigned char)x;x>>=8;}}
static void report(unsigned char b[32],unsigned op,uint32_t pid,int32_t code){memset(b,0,32);memcpy(b,"WGD1",4);b[4]=1;b[6]=(unsigned char)op;put32(b+8,pid);put32(b+16,(uint32_t)code);}
static int raw_local(int fd){int t=0;socklen_t n=sizeof t;if(getsockopt(fd,SOL_SOCKET,SO_TYPE,&t,&n)||t!=SOCK_SEQPACKET)return 0;n=sizeof t;if(getsockopt(fd,SOL_SOCKET,SO_DOMAIN,&t,&n)||t!=AF_UNIX)return 0;return fcntl(fd,F_SETFD,FD_CLOEXEC)==0&&(fcntl(fd,F_GETFL)&O_NONBLOCK);}
static int actual_cancel(int timeout){struct pollfd p={.fd=REPORT,.events=POLLIN};unsigned char got[32],want[32];report(want,6,0,0);return poll(&p,1,timeout)>0&&read(REPORT,got,sizeof got)==sizeof got&&!memcmp(got,want,sizeof got);}
int main(int argc,char **argv,char **env){
 CHECK(argc==2&&!strcmp(argv[0],"/system/libexec/wing-native-dwm")&&!strcmp(argv[1],"--dunit-private-wing-dwm")&&!env[0]);
 for(int fd=30;fd<=33;fd++)CHECK(raw_local(fd));
 for(int fd=20;fd<=22;fd++)CHECK(fcntl(fd,F_GETFD)==-1&&errno==EBADF);
 CHECK(dunit_socket_use_grant(0)==0&&socket(AF_INET,SOCK_STREAM,0)==-1&&errno==EACCES&&socket(AF_INET6,SOCK_STREAM,0)==-1&&errno==EACCES);
 CHECK(syscall(SYS_ABI_QUERY,(long)DUNIT_ABI_QUERY_PROCESS_LAUNCH,(long)DUNIT_PROCESS_LAUNCH_VERSION_V1,0L,0L,0L,0L)==DUNIT_PROCESS_LAUNCH_ORDINARY);
 MARK("WING_DWM_NEGATIVE exact DWM typed 30..33; empty env; no IP authority; ordinary SpawnArgs");
 unsigned char b[32];uint32_t pid=(uint32_t)getpid();CHECK(pid>1&&pid<UINT32_MAX);
#if DWM_NEGATIVE_MODE == 1
 /* Report a deliberately wrong DWM identity, never an actual UI child. */
 report(b,1,pid+1,0);CHECK(write(REPORT,b,sizeof b)==sizeof b);
 MARK("WING_DWM_NEGATIVE wrong READY identity sent");
 CHECK(actual_cancel(20000));MARK("WING_DWM_NEGATIVE actual private CANCEL received; no child launched");
#elif DWM_NEGATIVE_MODE == 2
 /* The real PID1 READY deadline expires first; only after actual CANCEL
  * do we send late valid READY. No child was ever launched. */
 struct timespec begin,end;CHECK(clock_gettime(CLOCK_MONOTONIC,&begin)==0);
 CHECK(actual_cancel(90000));CHECK(clock_gettime(CLOCK_MONOTONIC,&end)==0);
 int64_t elapsed=((int64_t)end.tv_sec-begin.tv_sec)*1000+((int64_t)end.tv_nsec-begin.tv_nsec)/1000000;
 /* PID1 starts its 60s deadline before the actual ELF spawn; report observed
  * native monotonic elapsed with a narrow launch-overhead allowance. */
 CHECK(elapsed>=55000&&elapsed<=90000);
 char line[128];int n=snprintf(line,sizeof line,"WING_DWM_NEGATIVE actual timeout CANCEL received before READY after %lld ms\n",(long long)elapsed);CHECK(n>0&&(size_t)n<sizeof line&&write(1,line,(size_t)n)==n);
 report(b,1,pid,0);CHECK(write(REPORT,b,sizeof b)==sizeof b);
 report(b,5,0,-EACCES);CHECK(write(REPORT,b,sizeof b)==sizeof b);
 MARK("WING_DWM_NEGATIVE late actual READY and no-child failure sent");
#else
#error unknown negative case
#endif
 for(int fd=30;fd<=33;fd++)CHECK(close(fd)==0);
 return 0;
}
