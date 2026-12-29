#define _POSIX_C_SOURCE 200809L
#include <stdlib.h>
#include <errno.h>
#include <stdio.h>
#include <unistd.h>
#include <spawn.h>
#include <sys/wait.h>
#include <stdint.h>
#include <string.h>
extern char **environ;
extern int rust_startup_test(intptr_t argc,const unsigned char *const *argv,const unsigned char *const *envp);
extern int rust_startup_after_mutation(void);
_Static_assert(sizeof(intptr_t)==8 && sizeof(char*)==8 && sizeof(int)==4,"Dunit CRT LP64 ABI");
int main(int argc,char **argv,char **envp) {
    if(argc==1) {
        char maxarg[129]; memset(maxarg,'x',128); maxarg[128]=0;
        char unicodearg[]={(char)0xc3,(char)0xa9,0};
        char rawarg[]={(char)0xff,(char)0xfe,0};
        char unicodeenv[]={'D','U','N','I','T','_','R','A','W','=',(char)0xe9,(char)0x9b,(char)0xaa,0};
        char rawenv[]={'D','U','N','I','T','_','R','A','W','=',(char)0xff,(char)0xfe,0};
        char *const av[]={"/app/rust_std_startup","",unicodearg,maxarg,"--startup-child",NULL};
        char *const ep[]={"DUNIT_TEST=first=second",unicodeenv,"BROKEN","","DUNIT_EMPTY=",NULL};
        char *const invalid_av[]={av[0],rawarg,NULL};
        char *const invalid_ep[]={rawenv,NULL};
        char overlong[130]; memset(overlong,'x',129); overlong[129]=0;
        char *const too_long[]={av[0],overlong,NULL};
        char *too_many[18]; for(int i=0;i<17;i++) too_many[i]=av[0]; too_many[17]=NULL;
        pid_t refused=-99;
        if(posix_spawn(&refused,av[0],NULL,NULL,invalid_av,ep)!=EINVAL || refused!=-99) return 34;
        if(posix_spawn(&refused,av[0],NULL,NULL,av,invalid_ep)!=EINVAL || refused!=-99) return 35;
        if(posix_spawn(&refused,av[0],NULL,NULL,too_long,ep)!=E2BIG || refused!=-99) return 36;
        if(posix_spawn(&refused,av[0],NULL,NULL,too_many,ep)!=E2BIG || refused!=-99) return 37;
        pid_t child=0; int status=0;
        int rc=posix_spawn(&child,av[0],NULL,NULL,av,ep);
        if(rc){ printf("native posix_spawn: %d\n",rc); return 30; }
        if(waitpid(child,&status,0)!=child || !WIFEXITED(status) || WEXITSTATUS(status)!=0) {
            printf("native child status: %d\n",status); return 33;
        }
        puts("[RUST-STD-STARTUP] SpawnArgs invalid UTF-8/oversize refused; native spawn/wait status exact");
        return 0;
    }
    if(argc!=5 || argv[argc]!=NULL || envp!=argv+argc+1 || environ!=envp) return 31;
    int result=rust_startup_test((intptr_t)argc,(const unsigned char*const*)argv,(const unsigned char*const*)envp);
    if(result){ printf("[RUST-STD-STARTUP] subtest=%d\n",result); return result; }
    argv[2][0]='z';
    char local_raw[]={(char)0xff,(char)0xfe,0};
    if(setenv("DUNIT_TEST","changed",1) || unsetenv("DUNIT_RAW") || setenv("DUNIT_LOCAL_RAW",local_raw,1)) return 32;
    result=rust_startup_after_mutation();
    if(result){ printf("[RUST-STD-STARTUP] subtest=%d\n",result); return result; }
    puts("[RUST-STD-STARTUP] real SpawnArgs CRT argv/env bytes, exact bounds, immutable snapshot and live getenv exact");
    return 0;
}
