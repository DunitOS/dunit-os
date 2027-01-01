#define _GNU_SOURCE
#include "pcm_wire.h"
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <spawn.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define SERVICE "/system/libexec/wing-native-pcm-service"
#define SERVICE_ARG "--dunit-private-wing-audio"
enum { AUDIO_FD=23, EXTRA_FD=24 };
static int64_t now_ms(void) {
    struct timespec t;
    if(clock_gettime(CLOCK_MONOTONIC,&t)!=0)return -1;
    return (int64_t)t.tv_sec*1000+t.tv_nsec/1000000;
}
static int bounded_wait(pid_t pid,int expected) {
    int64_t begin=now_ms();
    if(begin<0)return 0;
    for(;;){int status=0;pid_t got=waitpid(pid,&status,WNOHANG);
        if(got==pid)return WIFEXITED(status)&&WEXITSTATUS(status)==expected;
        if(got<0&&errno!=EINTR)return 0;
        int64_t now=now_ms();if(now<0||now-begin>5000){(void)kill(pid,SIGKILL);return 0;}
        struct timespec t={0,5000000};nanosleep(&t,NULL);}
}
static int wait_readable(int fd) {
    struct pollfd p={fd,POLLIN,0};
    int n=poll(&p,1,3000);
    return n==1&&(p.revents&POLLIN)&&!(p.revents&(POLLERR|POLLNVAL));
}
static int exact_hello(int fd) {
    unsigned char packet[24],reply[PCM_WIRE_REPLY];
    pcm_header(packet,PCM_HELLO,1,8);pcm_store32(packet+16,PCM_RATE);
    pcm_store16(packet+20,PCM_CHANNELS);pcm_store16(packet+22,1);
    if(write(fd,packet,sizeof packet)!=sizeof packet||!wait_readable(fd)||read(fd,reply,sizeof reply)!=sizeof reply)return 0;
    return pcm_load32(reply)==PCM_MAGIC&&pcm_load16(reply+4)==PCM_VERSION&&
        pcm_load16(reply+6)==(PCM_HELLO|0x8000u)&&pcm_load32(reply+8)==1&&pcm_load32(reply+12)==32&&
        pcm_load32(reply+16)==PCM_OK&&pcm_load32(reply+20)==PCM_READY&&pcm_load32(reply+24)==PCM_RING_FRAMES&&
        pcm_load32(reply+28)==0&&pcm_load64(reply+32)==0&&pcm_load64(reply+40)==0;
}
static int run_case(int mode) {
    /* 0 missing, 1 wrong argv, 2 extra argv, 3 wrong type, 4 extra fd,
     * 5 nonempty network env, 6 valid single private endpoint + EOF. */
    int p[2]={-1,-1};
    if(mode==3){if(pipe2(p,O_NONBLOCK|O_CLOEXEC))return 0;}
    else if(mode!=0&&socketpair(AF_UNIX,SOCK_SEQPACKET|SOCK_NONBLOCK|SOCK_CLOEXEC,0,p))return 0;
    if(p[0]==AUDIO_FD||p[0]==EXTRA_FD||p[1]==AUDIO_FD||p[1]==EXTRA_FD)goto refused;
    posix_spawn_file_actions_t actions;
    int e=posix_spawn_file_actions_init(&actions);
    if(e)goto refused;
    if(mode!=0)e=posix_spawn_file_actions_adddup2(&actions,p[0],AUDIO_FD);
    if(!e&&mode==4)e=posix_spawn_file_actions_adddup2(&actions,p[1],EXTRA_FD);
    char *args[]={SERVICE,mode==1?"--fd":SERVICE_ARG,mode==2?"extra":NULL,NULL};
    char *clear[]={NULL};char *net[]={"DUNIT_NET_ROOT=1",NULL};
    pid_t pid=0;
    if(!e)e=posix_spawn(&pid,SERVICE,&actions,NULL,args,mode==5?net:clear);
    posix_spawn_file_actions_destroy(&actions);
    if(e)goto refused;
    if(p[0]>=0){close(p[0]);p[0]=-1;}
    int ok=1;
    if(mode==6)ok=exact_hello(p[1]);
    if(p[1]>=0){close(p[1]);p[1]=-1;}
    return bounded_wait(pid,mode==6?0:2)&&ok;
refused:
    if(p[0]>=0)close(p[0]);
    if(p[1]>=0)close(p[1]);
    return 0;
}
int main(void) {
    const char *names[]={"missing fd", "wrong arg", "extra arg", "wrong descriptor type", "extra fd", "network env", "valid HELLO/EOF"};
    for(int i=0;i<7;++i){
        if(!run_case(i)){fprintf(stderr,"WING_PCM_STARTUP_NATIVE_FAIL case=%s errno=%d\n",names[i],errno);return 1;}
        char msg[100];int count=snprintf(msg,sizeof msg,"WING_PCM_STARTUP_CASE_PASS %s\n",names[i]);
        if(count<0||(size_t)count>=sizeof msg||write(STDOUT_FILENO,msg,(size_t)count)!=count)return 1;
    }
    const char final[]="WING_PCM_STARTUP_NATIVE_PASS seven actual private start/reap cases\n";
    return write(STDOUT_FILENO,final,sizeof final-1)!=sizeof final-1;
}
