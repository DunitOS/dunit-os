#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/wait.h>
#include <spawn.h>
#include <unistd.h>
#define CHECK(x) do { if (!(x)) { fprintf(stderr,"ATTACHMENT FAIL line=%d errno=%d\n",__LINE__,errno); return 1; } } while (0)
extern char **environ;
static long op(long op,int fd,void *data,size_t len,long attachment) {
    return syscall(122L,op,(long)fd,(long)data,(long)len,0L,attachment);
}
static long size(int fd) { return syscall(123L,1L,(long)fd,0L,0L,0L,0L); }
static int child(int argc,char **argv) {
    CHECK(argc==3);
    int old=atoi(argv[2]);
    CHECK(fcntl(old,F_GETFD)==-1 && errno==EBADF);
    unsigned char data[32]; memset(data,0xa5,sizeof data);
    uint32_t fd=UINT32_MAX;
    CHECK(read(10,data,sizeof data)==-1 && errno==EOPNOTSUPP && data[0]==0xa5);
    CHECK(op(4,10,data,3,(long)&fd)==-1 && errno==EMSGSIZE && fd==UINT32_MAX && data[0]==0xa5);
    CHECK(op(4,10,data,sizeof data,(long)data)==-1 && errno==EINVAL && data[0]==0xa5);
    puts("TYPED_ATTACHMENT_RETAIN_QUEUE_PASS");
    CHECK(op(4,10,data,sizeof data,(long)&fd)==8 && fd!=UINT32_MAX);
    CHECK(!memcmp(data,"sealed!",8));
    long actual_size=size(fd); int actual_flags=fcntl(fd,F_GETFD); fprintf(stderr,"TYPED Fd=%u size=%ld flags=%d errno=%d\n",fd,actual_size,actual_flags,errno); CHECK(actual_size==4097 && actual_flags==FD_CLOEXEC);
    unsigned char *map=mmap(NULL,4097,PROT_READ,MAP_SHARED,fd,0);
    CHECK(map!=MAP_FAILED);
    CHECK(close(fd)==0);
    for(size_t i=0;i<4097;++i)CHECK(map[i]==(unsigned char)((i*17+3)%251));
    CHECK(munmap(map,4097)==0);
    puts("TYPED_ATTACHMENT_CHILD_MAPPING_PASS");
    fd=UINT32_MAX;
    CHECK(op(4,10,data,sizeof data,(long)&fd)==-1 && errno==EOPNOTSUPP && fd==UINT32_MAX);
    CHECK(read(10,data,sizeof data)==5 && !memcmp(data,"plain",5));
    CHECK(write(10,"done",4)==4 && close(10)==0);
    return 0;
}
int main(int argc,char **argv) {
    if(argc>1)return child(argc,argv);
    uint32_t f[2];
    CHECK(syscall(121L,192L,(long)f,0L,0L,0L,0L)==0);
    unsigned char source[4097];
    for(size_t i=0;i<sizeof source;++i)source[i]=(unsigned char)((i*17+3)%251);
    long fd=syscall(123L,0L,(long)source,(long)sizeof source,0L,0L,0L);
    CHECK(fd>=0 && fd!=10 && size(fd)==sizeof source);
    CHECK(op(3,f[0],"sealed!",8,fd)==8);
    CHECK(write(f[0],"plain",5)==5);
    // Queue owns the sealed buffer after the source descriptor closes.
    memset(source,0,sizeof source);
    CHECK(close(fd)==0);
    char num[16]; snprintf(num,sizeof num,"%ld",fd);
    char *args[]={"/app/typed_attachment","child",num,NULL};
    posix_spawn_file_actions_t actions;
    CHECK(posix_spawn_file_actions_init(&actions)==0);
    CHECK(posix_spawn_file_actions_adddup2(&actions,f[1],10)==0);
    pid_t pid; int status;
    CHECK(posix_spawn(&pid,args[0],&actions,NULL,args,environ)==0);
    CHECK(posix_spawn_file_actions_destroy(&actions)==0);
    CHECK(close(f[1])==0);
    CHECK(waitpid(pid,&status,0)==pid && WIFEXITED(status) && WEXITSTATUS(status)==0);
    unsigned char reply[8];
    CHECK(read(f[0],reply,sizeof reply)==4 && !memcmp(reply,"done",4));
    CHECK(read(f[0],reply,sizeof reply)==0 && close(f[0])==0);
    puts("TYPED_ATTACHMENT_PARENT_CHILD_PASS");
    return 0;
}
