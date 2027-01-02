/* Independent native pipe2, poll and spawn-action ABI and runtime witness. */
#define _GNU_SOURCE
#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <spawn.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>
#define SELF "/app/native-capture-witness"
#define OUT 196613u
#define ERR 180009u
_Static_assert(sizeof(struct pollfd)==8&&_Alignof(struct pollfd)==4&&offsetof(struct pollfd,fd)==0
    &&offsetof(struct pollfd,events)==4&&offsetof(struct pollfd,revents)==6,"pollfd ABI");
_Static_assert(sizeof(nfds_t)==8&&_Generic((nfds_t)0,unsigned long:1,default:0),"nfds_t ABI");
_Static_assert(POLLIN==1&&POLLOUT==4&&POLLERR==8&&POLLHUP==16&&POLLNVAL==32,"poll flags");
_Static_assert(O_CLOEXEC==02000000&&O_NONBLOCK==04000&&F_GETFL==3&&F_SETFL==4&&F_DUPFD_CLOEXEC==1030,"fd flags");
#define FN(name,...) _Static_assert(_Generic(&(name),__VA_ARGS__:1,default:0),#name)
FN(pipe2,int(*)(int*,int));FN(poll,int(*)(struct pollfd*,nfds_t,int));
FN(posix_spawn_file_actions_adddup2,int(*)(posix_spawn_file_actions_t*,int,int));
FN(posix_spawn_file_actions_addclose,int(*)(posix_spawn_file_actions_t*,int));
FN(fcntl,int(*)(int,int,...));
static unsigned char pattern(size_t i,unsigned salt){return (unsigned char)(i*13u+salt);}
static void emit(int fd,size_t n,unsigned salt){
    unsigned char data[4096];size_t at=0;
    while(at<n){size_t take=n-at<sizeof data?n-at:sizeof data;
        for(size_t i=0;i<take;++i)data[i]=pattern(at+i,salt);
        size_t done=0;while(done<take){ssize_t k=write(fd,data+done,take-done);assert(k>0);done+=(size_t)k;}
        at+=take;
    }
}
static void closed(int fd){errno=0;assert(fcntl(fd,F_GETFD)==-1&&errno==EBADF);}
static void absent_child(void){int s=0;errno=0;assert(waitpid(-1,&s,WNOHANG)==-1&&errno==ECHILD);}
static void pair(int p[2],int flags){
    assert(!pipe2(p,flags)&&p[0]>=3&&p[1]>=3&&p[0]!=p[1]);
    for(int i=0;i<2;++i){
        assert((fcntl(p[i],F_GETFD)&FD_CLOEXEC)==((flags&O_CLOEXEC)?FD_CLOEXEC:0));
        assert((fcntl(p[i],F_GETFL)&O_NONBLOCK)==(flags&O_NONBLOCK));
    }
}
static void table_boundary(void){
    int p[2];pair(p,O_CLOEXEC);int slots[1024];size_t count=0;
    for(;;){int fd=fcntl(p[0],F_DUPFD_CLOEXEC,3L);
        if(fd<0){assert(errno==ENFILE);break;}
        assert(count<sizeof slots/sizeof slots[0]);slots[count++]=fd;
    }
    assert(count>1000);
    int vacancy=slots[--count];assert(!close(vacancy));closed(vacancy);
    int refused[]={-101,-102};errno=0;
    assert(pipe2(refused,O_CLOEXEC|O_NONBLOCK)==-1&&errno==ENFILE);
    assert(refused[0]==-101&&refused[1]==-102);closed(vacancy);
    int again=fcntl(p[0],F_DUPFD_CLOEXEC,3L);assert(again==vacancy&&!close(again));closed(again);
    while(count){int fd=slots[--count];assert(!close(fd));}
    assert(!close(p[0])&&!close(p[1]));closed(p[0]);closed(p[1]);
}
int main(int argc,char **argv){
    if(argc==2&&!strcmp(argv[1],"flood")){
        unsigned char c;assert(read(0,&c,1)==0);emit(1,OUT,7);emit(2,ERR,193);return 53;
    }
    if(argc!=1){puts("DUNIT_UNEXPECTED_CAPTURE_CHILD");return 99;}
    int p[2];pair(p,O_CLOEXEC|O_NONBLOCK);
    unsigned char buf[4096];errno=0;assert(read(p[0],buf,1)==-1&&errno==EAGAIN);
    assert(write(p[1],"abc",3)==3&&!close(p[1]));closed(p[1]);
    struct pollfd row={p[0],POLLIN,0};assert(poll(&row,1,1000)==1&&(row.revents&POLLIN));
    assert(read(p[0],buf,3)==3&&!memcmp(buf,"abc",3));
    assert(read(p[0],buf,1)==0&&!close(p[0]));closed(p[0]);
    pair(p,O_CLOEXEC);assert(!close(p[0]));errno=0;assert(write(p[1],"x",1)==-1&&errno==EPIPE);assert(!close(p[1]));
    table_boundary();

    int in[2],out[2],err[2];pair(in,O_CLOEXEC);pair(out,O_CLOEXEC);pair(err,O_CLOEXEC);
    posix_spawn_file_actions_t a;assert(!posix_spawn_file_actions_init(&a));
    assert(!posix_spawn_file_actions_adddup2(&a,in[0],0));
    assert(!posix_spawn_file_actions_adddup2(&a,out[1],1));
    assert(!posix_spawn_file_actions_adddup2(&a,err[1],2));
    char *av[]={SELF,"flood",0},*env[]={0};pid_t pid=-1;
    assert(!close(in[1]));closed(in[1]);
    assert(!posix_spawn(&pid,SELF,&a,0,av,env)&&pid>0);
    assert(!posix_spawn_file_actions_destroy(&a));
    assert(!fcntl(out[0],F_SETFL,(long)(fcntl(out[0],F_GETFL)|O_NONBLOCK)));
    assert(!fcntl(err[0],F_SETFL,(long)(fcntl(err[0],F_GETFL)|O_NONBLOCK)));
    assert(!(fcntl(out[1],F_GETFL)&O_NONBLOCK)&&!(fcntl(err[1],F_GETFL)&O_NONBLOCK));
    assert(!close(in[0])&&!close(out[1])&&!close(err[1]));
    closed(in[0]);closed(out[1]);closed(err[1]);
    struct pollfd rows[2]={{out[0],POLLIN,0},{err[0],POLLIN,0}};
    size_t counts[2]={0,0};const size_t limit[2]={OUT,ERR};const unsigned salts[2]={7,193};
    while(rows[0].fd>=0||rows[1].fd>=0){
        int n=poll(rows,2,10000);assert(n>0&&n<=2);
        for(int i=0;i<2;++i){
            if(!rows[i].revents)continue;
            assert(rows[i].fd>=0&&!(rows[i].revents&POLLNVAL));
            ssize_t k=read(rows[i].fd,buf,sizeof buf);
            if(k<0){assert(errno==EAGAIN||errno==EINTR);continue;}
            if(k==0){int fd=rows[i].fd;assert(!close(fd));closed(fd);rows[i].fd=-1;continue;}
            assert((size_t)k<=limit[i]-counts[i]);
            for(ssize_t j=0;j<k;++j)assert(buf[j]==pattern(counts[i]+(size_t)j,salts[i]));
            counts[i]+=(size_t)k;
        }
    }
    int status=0;assert(counts[0]==OUT&&counts[1]==ERR);
    assert(waitpid(pid,&status,0)==pid&&WIFEXITED(status)&&WEXITSTATUS(status)==53);absent_child();

    pair(p,O_CLOEXEC|O_NONBLOCK);assert(!posix_spawn_file_actions_init(&a));
    assert(!posix_spawn_file_actions_adddup2(&a,p[1],1));
    assert(!posix_spawn_file_actions_addchdir_np(&a,"/tmp/absent-stage10-c"));
    pid=-1;assert(posix_spawn(&pid,SELF,&a,0,av,env)==ENOENT&&pid==-1);
    assert(!posix_spawn_file_actions_destroy(&a));assert(!close(p[1]));
    assert(read(p[0],buf,1)==0&&!close(p[0]));absent_child();
    puts("DUNIT_NATIVE_CAPTURE_C_ABI_PASS two_streams=196613+180009 eof=ok pair_full=atomic child=53");
    return 0;
}
