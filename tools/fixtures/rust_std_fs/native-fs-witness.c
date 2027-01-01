#define _POSIX_C_SOURCE 200809L
#include <errno.h>
#include <fcntl.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>
#define C(x) do { if(!(x)){fprintf(stderr,"DUNIT_NATIVE_FS_FAIL line=%d errno=%d\n",__LINE__,errno);return 1;} } while(0)
#define FN(name,type) _Static_assert(_Generic(&(name),type:1,default:0),#name)
_Static_assert(sizeof(struct stat)==144&&_Alignof(struct stat)==8,"stat layout");
_Static_assert(offsetof(struct stat,st_dev)==0&&offsetof(struct stat,st_ino)==8&&offsetof(struct stat,st_nlink)==16&&offsetof(struct stat,st_mode)==24&&offsetof(struct stat,st_uid)==28&&offsetof(struct stat,st_gid)==32&&offsetof(struct stat,st_rdev)==40&&offsetof(struct stat,st_size)==48&&offsetof(struct stat,st_blksize)==56&&offsetof(struct stat,st_blocks)==64&&offsetof(struct stat,st_atim)==72&&offsetof(struct stat,st_mtim)==88&&offsetof(struct stat,st_ctim)==104,"stat offsets");
_Static_assert(sizeof(mode_t)==4&&(mode_t)-1>0&&sizeof(off_t)==8&&(off_t)-1<0,"C scalar ABI");
_Static_assert(O_RDONLY==0&&O_WRONLY==1&&O_RDWR==2&&O_CREAT==0100&&O_EXCL==0200&&O_TRUNC==01000&&O_APPEND==02000&&O_CLOEXEC==02000000&&F_DUPFD_CLOEXEC==1030&&SEEK_SET==0&&SEEK_CUR==1&&SEEK_END==2,"C flags");
_Static_assert(S_IFMT==0170000&&S_IFREG==0100000&&S_IFDIR==0040000&&S_IFCHR==0020000,"file kinds");
FN(open,int(*)(const char*,int,...)); FN(fcntl,int(*)(int,int,...));
FN(lseek,off_t(*)(int,off_t,int)); FN(ftruncate,int(*)(int,off_t));
FN(fstat,int(*)(int,struct stat*)); FN(stat,int(*)(const char*,struct stat*)); FN(lstat,int(*)(const char*,struct stat*));
FN(fsync,int(*)(int)); FN(fdatasync,int(*)(int)); FN(close,int(*)(int));
FN(mkdir,int(*)(const char*,mode_t)); FN(unlink,int(*)(const char*)); FN(rmdir,int(*)(const char*));
static unsigned char large[65537];
int main(void){
    const char*dir="/tmp/rust-fs-cabi"; const char*path="/tmp/rust-fs-cabi/file.bin";
    struct stat s;
    C(mkdir(dir,0700)==0&&stat(dir,&s)==0&&S_ISDIR(s.st_mode));
    int f=open(path,O_RDWR|O_CREAT|O_EXCL|O_CLOEXEC,0600);
    C(f>=0&&fcntl(f,F_GETFD)==FD_CLOEXEC);
    C(write(f,"abcdef",6)==6&&fstat(f,&s)==0&&S_ISREG(s.st_mode)&&s.st_size==6);
    int dup=fcntl(f,F_DUPFD_CLOEXEC,0L);
    C(dup>=0&&dup!=f&&fcntl(dup,F_GETFD)==FD_CLOEXEC);
    C(lseek(dup,2,SEEK_SET)==2&&lseek(f,0,SEEK_CUR)==2);
    char b[16];C(read(dup,b,2)==2&&!memcmp(b,"cd",2)&&lseek(f,0,SEEK_CUR)==4);
    C(close(dup)==0&&ftruncate(f,3)==0&&lseek(f,0,SEEK_CUR)==4);
    C(ftruncate(f,6)==0&&lseek(f,0,SEEK_CUR)==4&&lseek(f,0,SEEK_SET)==0);
    C(read(f,b,6)==6&&!memcmp(b,"abc\0\0\0",6));
    C(fsync(f)==0&&fdatasync(f)==0);
    /* Pinned musl returns an actual page-sized short write (not EINVAL
     * from the raw kernel). Verify the real count and restore the witness. */
    ssize_t short_write=write(f,large,sizeof large);
    printf("DUNIT_NATIVE_FS_CABI_SHORT %zd\n",short_write);
    C(short_write==4096&&ftruncate(f,6)==0);
    int append=open(path,O_WRONLY|O_APPEND|O_CLOEXEC);
    C(append>=0&&lseek(append,0,SEEK_SET)==0&&write(append,"XY",2)==2&&close(append)==0);
    C(lstat(path,&s)==0&&s.st_size==8&&unlink(path)==0);
    C(stat(path,&s)<0&&errno==ENOENT&&fstat(f,&s)==0&&s.st_size==8);
    C(lseek(f,-2,SEEK_END)==6&&read(f,b,2)==2&&!memcmp(b,"XY",2));
    C(close(f)==0&&rmdir(dir)==0);
    puts("DUNIT_NATIVE_FS_CABI_PASS stat=144 type=size clone=shared truncate=zeros append=ok unlink=open native_short=4096");
    return 48;
}
