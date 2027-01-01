/* Independent native libc cwd/environment ABI witness; no concurrent mutation. */
#define _POSIX_C_SOURCE 200809L
#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>
extern char **environ;
#define FN(name, ...) _Static_assert(_Generic(&(name),__VA_ARGS__:1,default:0),#name)
FN(getcwd,char *(*)(char*,size_t));FN(chdir,int(*)(const char*));
FN(getenv,char*(*)(const char*));FN(setenv,int(*)(const char*,const char*,int));
FN(unsetenv,int(*)(const char*));
_Static_assert(_Generic(environ,char**:1,default:0),"environ");
_Static_assert(ENAMETOOLONG==36&&ENOTDIR==20&&ENOENT==2&&EINVAL==22,"errno");
static unsigned count(const char *k){
    size_t n=strlen(k);unsigned hits=0;
    for(char **p=environ;p&&*p;++p)if(!strncmp(*p,k,n)&&(*p)[n]=='=')++hits;
    return hits;
}
int main(void){
    char saved[257],cwd[257],small[4];
    const char *dir="/tmp/rust-env-cabi",*absolute="/tmp/rust-env-cabi/relative";
    assert(getcwd(saved,sizeof saved)==saved&&saved[0]=='/');
    assert(!mkdir(dir,0700));assert(!chdir(dir));
    assert(getcwd(cwd,sizeof cwd)==cwd&&!strcmp(cwd,dir));
    memset(small,0x5a,sizeof small);errno=0;
    assert(!getcwd(small+1,1)&&errno==ENAMETOOLONG);
    for(size_t i=0;i<sizeof small;++i)assert((unsigned char)small[i]==0x5a);
    int fd=open("relative",O_WRONLY|O_CREAT|O_EXCL|O_CLOEXEC,0600);
    assert(fd>=0&&write(fd,"cwd",3)==3&&!close(fd));
    fd=open(absolute,O_RDONLY|O_CLOEXEC);char data[3];
    assert(fd>=0&&read(fd,data,3)==3&&!memcmp(data,"cwd",3)&&!close(fd));
    errno=0;assert(chdir("relative")==-1&&errno==ENOTDIR);
    errno=0;assert(chdir("absent")==-1&&errno==ENOENT);
    assert(getcwd(cwd,sizeof cwd)==cwd&&!strcmp(cwd,dir));
    assert(!chdir(saved));assert(getcwd(cwd,sizeof cwd)==cwd&&!strcmp(cwd,saved));
    assert(!unlink(absolute)&&!rmdir(dir));
    const char *k="DUNIT_C_ENV_ROUNDTRIP";assert(!getenv(k));
    assert(!setenv(k,"alpha=beta",1));const char *v=getenv(k);
    assert(v&&!strcmp(v,"alpha=beta")&&count(k)==1);
    assert(!setenv(k,"ignored",0));v=getenv(k);assert(v&&!strcmp(v,"alpha=beta"));
    assert(!setenv(k,"changed",1));v=getenv(k);assert(v&&!strcmp(v,"changed")&&count(k)==1);
    assert(!setenv("DUNIT_C_ENV_EMPTY","",1));v=getenv("DUNIT_C_ENV_EMPTY");assert(v&&!*v);
    errno=0;assert(setenv("","a",1)==-1&&errno==EINVAL);
    errno=0;assert(setenv("bad=name","a",1)==-1&&errno==EINVAL);
    char longval[301];memset(longval,'z',300);longval[300]=0;
    assert(!setenv("DUNIT_C_ENV_LONG",longval,1));
    v=getenv("DUNIT_C_ENV_LONG");assert(v&&strlen(v)==300&&!memcmp(v,longval,301));
    char binary[]={(char)0xff,'=','X',0};assert(!setenv("DUNIT_C_ENV_BINARY",binary,1));
    v=getenv("DUNIT_C_ENV_BINARY");assert(v&&!memcmp(v,binary,sizeof binary));
    const char *keys[]={k,"DUNIT_C_ENV_EMPTY","DUNIT_C_ENV_LONG","DUNIT_C_ENV_BINARY"};
    for(size_t i=0;i<sizeof keys/sizeof keys[0];++i)
        assert(!unsetenv(keys[i])&&!getenv(keys[i])&&count(keys[i])==0);
    puts("DUNIT_NATIVE_ENV_C_ABI_PASS cwd=actual small=unchanged env=actual binary=3 local=300");
    return 0;
}
