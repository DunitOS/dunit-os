#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include <sys/mman.h>
#include <sys/wait.h>
#include <spawn.h>
#include <fcntl.h>
#include <errno.h>
#define SEAL 123
extern char **environ;
static long sealed_create(const void *src,size_t len) {return syscall(SEAL,0,src,len,0,0,0);}
static long sealed_size(int fd) {return syscall(SEAL,1,fd,0,0,0,0);}
int main(int argc,char **argv)
{
    if(argc==3&&!strcmp(argv[1],"child")){
        int fd=atoi(argv[2]);
        if(fcntl(fd,F_GETFD)!=-1||errno!=EBADF)return 90;
        puts("SEALED_COPY_NO_AMBIENT_INHERITANCE_PASS");return 0;
    }
    unsigned char src[4097];
    for(size_t i=0;i<sizeof src;++i)src[i]=(unsigned char)((i*17+3)%251);
    long fd=sealed_create(src,sizeof src);
    if(fd<0||sealed_size(fd)!=sizeof src)return 1;
    if(!(fcntl(fd,F_GETFD)&FD_CLOEXEC))return 2;
    if(sealed_size(1)!=-1||errno!=EBADF)return 3;
    int duplicate=dup(fd);
    if(duplicate<0||sealed_size(duplicate)!=sizeof src)return 4;
    if(close(fd))return 5;
    char fdtext[24];snprintf(fdtext,sizeof fdtext,"%d",duplicate);
    char *args[]={"/app/sealed_copy","child",fdtext,NULL};
    pid_t pid;int status;
    if(fcntl(duplicate,F_SETFD,0)||posix_spawn(&pid,args[0],NULL,NULL,args,environ)||waitpid(pid,&status,0)!=pid||!WIFEXITED(status)||WEXITSTATUS(status))return 6;
    unsigned char *map=mmap(NULL,sizeof src,PROT_READ,MAP_SHARED,duplicate,0);
    if(map==MAP_FAILED||memcmp(map,src,sizeof src))return 7;
    memset(src,0,sizeof src);
    for(size_t i=0;i<sizeof src;++i)if(map[i]!=(unsigned char)((i*17+3)%251))return 8;
    for(size_t i=sizeof src;i<8192;++i)if(((volatile const unsigned char*)map)[i]!=0)return 9;
    if(mmap(NULL,sizeof src-1,PROT_READ,MAP_SHARED,duplicate,0)!=MAP_FAILED)return 10;
    if(mmap(NULL,sizeof src,PROT_READ|PROT_WRITE,MAP_SHARED,duplicate,0)!=MAP_FAILED)return 11;
    if(mprotect(map,8192,PROT_NONE)||mprotect(map,8192,PROT_READ))return 12;
    if(mprotect(map,8192,PROT_READ|PROT_WRITE)!=-1||errno!=EINVAL)return 13;
    if(mprotect(map,8192,PROT_READ|PROT_EXEC)!=-1||errno!=EINVAL)return 14;
    puts("SEALED_COPY_IMMUTABLE_BYTES_AND_CEILING_PASS");
    if(close(duplicate))return 15;
    for(size_t i=0;i<sizeof src;++i)if(map[i]!=(unsigned char)((i*17+3)%251))return 16;
    if(munmap(map,sizeof src))return 17;
    puts("SEALED_COPY_DUP_CLOSE_MAPPING_LIFETIME_PASS");
    return 0;
}
