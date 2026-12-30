#include <sys/socket.h>
#include <unistd.h>
#include <stdint.h>
#include <errno.h>
#include <string.h>
#include <stdio.h>
#include <fcntl.h>
#define OP 122
static long invoke(unsigned op,int fd,void *ptr,size_t len) {return syscall(OP,op,fd,ptr,len,0,0);}
int main(void) {
    int p[2];
    if(socketpair(AF_UNIX,SOCK_SEQPACKET|SOCK_NONBLOCK|SOCK_CLOEXEC,0,p))return 1;
    uint32_t info[8]={0};
    if(invoke(0,p[0],info,sizeof info)||info[0]!=1||info[1]!=32||info[2]!=1||info[3]!=4096||info[4]!=8||info[5]!=29||info[6]||info[7])return 2;
    if(invoke(0,1,info,sizeof info)!=-1||errno!=EBADF||invoke(1,1,NULL,0)!=-1||errno!=EBADF)return 3;
    if(invoke(0,p[0],info,4)!=-1||errno!=EINVAL)return 4;
    if(syscall(OP,0,p[0],info,sizeof info,1,0)!=-1||errno!=EINVAL)return 5;
    const char message[]="local packet";
    if(invoke(1,p[0],(void*)message,sizeof message)!=(long)sizeof message)return 6;
    if(invoke(0,p[1],info,sizeof info)||!(info[5]&2))return 7;
    char received[64]={0};
    if(invoke(2,p[1],received,4)!=-1||errno!=EMSGSIZE)return 8;
    if(invoke(2,p[1],received,sizeof received)!=(long)sizeof message||memcmp(received,message,sizeof message))return 9;
    if(invoke(2,p[1],received,sizeof received)!=-1||errno!=EAGAIN)return 10;
    close(p[0]);
    if(invoke(0,p[1],info,sizeof info)||info[5]!=26)return 11;
    if(invoke(2,p[1],received,sizeof received)!=0)return 12;
    if(invoke(1,p[1],(void*)message,sizeof message)!=-1||errno!=EPIPE)return 13;
    close(p[1]);puts("LOCAL_PACKET_TYPED_METADATA_IO_PASS");return 0;
}
