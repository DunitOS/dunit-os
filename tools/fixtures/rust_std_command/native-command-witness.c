/* Independent native posix_spawn/waitpid witness. */
#define _GNU_SOURCE
#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#include <spawn.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#define SELF "/app/native-command-witness"
#define DIR "/tmp/rust-command-cabi"
extern char **environ;
_Static_assert(sizeof(pid_t)==4&&_Generic((pid_t)0,int:1,default:0),"pid_t");
_Static_assert(sizeof(posix_spawn_file_actions_t)==80&&_Alignof(posix_spawn_file_actions_t)==8&&offsetof(posix_spawn_file_actions_t,__actions)==8,"spawn actions layout");
_Static_assert(WNOHANG==1&&WIFEXITED(37<<8)&&WEXITSTATUS(37<<8)==37&&WIFSIGNALED(11)&&!WIFEXITED(11),"wait status");
#define FN(name, ...) _Static_assert(_Generic(&(name),__VA_ARGS__:1,default:0),#name)
typedef int (*spawn_fn)(pid_t*,const char*,const posix_spawn_file_actions_t*,const posix_spawnattr_t*,char *const*,char *const*);
FN(posix_spawn,spawn_fn);
FN(posix_spawn_file_actions_init,int(*)(posix_spawn_file_actions_t*));
FN(posix_spawn_file_actions_destroy,int(*)(posix_spawn_file_actions_t*));
FN(posix_spawn_file_actions_addchdir_np,int(*)(posix_spawn_file_actions_t*,const char*));
FN(waitpid,pid_t(*)(pid_t,int*,int));FN(getpid,pid_t(*)(void));
static void create(const char *p,const char *s){
    int f=open(p,O_WRONLY|O_CREAT|O_EXCL|O_CLOEXEC,0600);assert(f>=0);
    size_t n=strlen(s);assert(write(f,s,n)==(ssize_t)n&&!close(f));
}
static void absent_child(void){
    int s=0;errno=0;assert(waitpid(-1,&s,WNOHANG)==-1&&errno==ECHILD);
}
static void rejected(char **av,char **ev,const posix_spawn_file_actions_t *fa,const char *path,int expected){
    pid_t bad=-1;assert(posix_spawn(&bad,path,fa,0,av,ev)==expected&&bad==-1);absent_child();
}
int main(int argc,char **argv){
    if(argc==2&&!strcmp(argv[1],"child")){
        char cwd[257];assert(getpid()>0&&getcwd(cwd,sizeof cwd)==cwd&&!strcmp(cwd,DIR));
        const char *v=getenv("DUNIT_C_CHILD");assert(v&&!strcmp(v,"child")&&!getenv("DUNIT_C_PARENT"));
        create("child.txt","cwd child");struct timespec t={0,1000000};
        for(unsigned i=0;i<10000;++i){
            int fd=open("release",O_RDONLY|O_CLOEXEC);if(fd>=0){assert(!close(fd));return 37;}
            assert(errno==ENOENT);assert(!nanosleep(&t,0));
        }return 99;
    }
    if(argc==2&&!strcmp(argv[1],"empty")){assert(!environ||!environ[0]);return 0;}
    if(argc!=1){puts("DUNIT_UNEXPECTED_CHILD");return 99;}
    char saved[257],cwd[257];assert(getpid()>0&&getcwd(saved,sizeof saved)==saved);
    assert(!mkdir(DIR,0700));assert(!setenv("DUNIT_C_PARENT","parent",1));
    char *av[]={SELF,"child",0},*ev[]={"DUNIT_C_CHILD=child",0};
    posix_spawn_file_actions_t fa;assert(!posix_spawn_file_actions_init(&fa));
    assert(!posix_spawn_file_actions_addchdir_np(&fa,DIR));
    pid_t pid=-1;assert(!posix_spawn(&pid,SELF,&fa,0,av,ev)&&pid>0&&pid!=getpid());
    assert(!posix_spawn_file_actions_destroy(&fa));
    int s=12345;assert(waitpid(pid,&s,WNOHANG)==0&&s==12345);
    create(DIR "/release","go");assert(waitpid(pid,&s,0)==pid&&WIFEXITED(s)&&WEXITSTATUS(s)==37);absent_child();
    int fd=open(DIR "/child.txt",O_RDONLY|O_CLOEXEC);char data[9];
    assert(fd>=0&&read(fd,data,sizeof data)==(ssize_t)sizeof data&&!memcmp(data,"cwd child",9)&&!close(fd));
    assert(getcwd(cwd,sizeof cwd)==cwd&&!strcmp(cwd,saved));
    const char *pv=getenv("DUNIT_C_PARENT");assert(pv&&!strcmp(pv,"parent"));
    char *empty[]={0},*ea[]={SELF,"empty",0};
    assert(!posix_spawn(&pid,SELF,0,0,ea,empty)&&pid>0);
    assert(waitpid(pid,&s,0)==pid&&WIFEXITED(s)&&WEXITSTATUS(s)==0);absent_child();
    char *many[18];many[0]=SELF;for(unsigned i=1;i<17;++i)many[i]="never";many[17]=0;
    rejected(many,empty,0,SELF,E2BIG);
    char longarg[130];memset(longarg,'x',129);longarg[129]=0;char *large[]={SELF,longarg,0};
    rejected(large,empty,0,SELF,E2BIG);
    char *manyenv[18];for(unsigned i=0;i<17;++i)manyenv[i]="K=V";manyenv[17]=0;
    char *never[]={SELF,"never",0};rejected(never,manyenv,0,SELF,E2BIG);
    char invalid[]={(char)0xff,0};char *badutf[]={SELF,invalid,0};rejected(badutf,empty,0,SELF,EINVAL);
    rejected(never,empty,0,"/app/absent-stage9-c",ENOENT);
    assert(!posix_spawn_file_actions_init(&fa));assert(!posix_spawn_file_actions_addchdir_np(&fa,DIR "/absent"));
    rejected(never,empty,&fa,SELF,ENOENT);assert(!posix_spawn_file_actions_destroy(&fa));
    assert(!unsetenv("DUNIT_C_PARENT"));
    assert(!unlink(DIR "/release")&&!unlink(DIR "/child.txt")&&!rmdir(DIR));
    puts("DUNIT_NATIVE_COMMAND_C_ABI_PASS child=37 nohang=0 cwd=isolated empty=0 reject=6");
    return 0;
}
