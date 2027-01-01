/* Explicit, closed zlib source recipe witness; ordinary process, no activation. */
#define _POSIX_C_SOURCE 200809L
#include <elf.h>
#include <errno.h>
#include <fcntl.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>
#define SRC "/zlib-src"
#define WORK "/tmp/pbc-zlib-work"
#define STAGE "/tmp/pbc-build-zlib"
#define PKG STAGE "/zlib"
#define CLANG "/app/clang"
#define AR "/app/llvm-ar"
#define SDK "--sysroot=/clang-sdk"
#define RES "-resource-dir=/clang-res"

static const char *units[]={"adler32","crc32","deflate","infback","inffast","inflate","inftrees","trees","zutil","compress","uncompr","gzclose","gzlib","gzread","gzwrite"};
static const char *headers[]={"crc32.h","deflate.h","gzguts.h","inffast.h","inffixed.h","inflate.h","inftrees.h","trees.h","zlib.h","zutil.h"};
static void must(int ok,const char *label) {
    if(!ok){fprintf(stderr,"[PBC-ZLIB-SOURCE] FAIL %s errno=%d\n",label,errno);exit(1);}
}
static void path(char *buf,size_t cap,const char *prefix,const char *name,const char *suffix) {
    int n=snprintf(buf,cap,"%s/%s%s",prefix,name,suffix);
    must(n>0&&(size_t)n<cap,"path bound");
}
static unsigned char *read_file(const char *name,size_t *size) {
    int fd=open(name,O_RDONLY);struct stat st;
    must(fd>=0&&fstat(fd,&st)==0&&S_ISREG(st.st_mode)&&st.st_size>0&&st.st_size<=4*1024*1024,"bounded regular input");
    size_t n=(size_t)st.st_size,off=0;unsigned char *b=malloc(n+1);must(b!=NULL,"allocate");
    while(off<n){ssize_t k=read(fd,b+off,n-off);if(k<0&&errno==EINTR)continue;must(k>0&&(size_t)k<=n-off,"read");off+=(size_t)k;}
    unsigned char tail;ssize_t k;do{k=read(fd,&tail,1);}while(k<0&&errno==EINTR);
    must(k==0&&close(fd)==0,"exact EOF");b[n]=0;*size=n;return b;
}
static void write_file(const char *name,const unsigned char *b,size_t n) {
    int fd=open(name,O_WRONLY|O_CREAT|O_EXCL,0600);must(fd>=0,"exclusive output");
    size_t off=0;while(off<n){ssize_t k=write(fd,b+off,n-off);if(k<0&&errno==EINTR)continue;must(k>0&&(size_t)k<=n-off,"write");off+=(size_t)k;}
    must(fsync(fd)==0&&close(fd)==0,"sync close");
    size_t len;unsigned char *check=read_file(name,&len);must(len==n&&!memcmp(check,b,n),"readback");free(check);
}
static void elf(const char *name,unsigned type) {
    size_t n;unsigned char *b=read_file(name,&n);Elf64_Ehdr h;
    must(n>=sizeof h,"ELF extent");memcpy(&h,b,sizeof h);
    must(!memcmp(h.e_ident,"\177ELF\002\001\001",7)&&h.e_type==type&&h.e_machine==EM_X86_64&&h.e_ehsize==sizeof h&&h.e_version==EV_CURRENT,"ELF target/type");
    if(type==ET_REL)must(h.e_entry==0&&h.e_shnum>0&&h.e_shentsize==sizeof(Elf64_Shdr),"object structure");
    if(type==ET_EXEC){
        must(h.e_entry&&h.e_phnum>0&&h.e_phnum<=256&&h.e_phentsize==sizeof(Elf64_Phdr)&&h.e_phoff<=n&&h.e_phnum<=(n-h.e_phoff)/sizeof(Elf64_Phdr),"executable headers");
        int rx=0,rw=0,stack=0;
        for(unsigned i=0;i<h.e_phnum;i++){Elf64_Phdr p;memcpy(&p,b+h.e_phoff+i*sizeof p,sizeof p);
            must(p.p_type!=PT_INTERP&&p.p_type!=PT_DYNAMIC&&!(p.p_type==PT_LOAD&&(p.p_flags&(PF_X|PF_W))==(PF_X|PF_W)),"static non-WX ELF");
            if(p.p_type==PT_LOAD&&(p.p_flags&PF_X))rx=1;
            if(p.p_type==PT_LOAD&&(p.p_flags&PF_W))rw=1;
            if(p.p_type==PT_GNU_STACK&&!(p.p_flags&PF_X))stack=1;
        }
        must(rx&&rw&&stack,"ELF segment protection");
    }
    free(b);
}
static void cp(const char *a,const char *b) {
    size_t n;unsigned char *bytes=read_file(a,&n);write_file(b,bytes,n);free(bytes);
}
static unsigned char *replace_once(unsigned char *src,size_t *n,const char *old,const char *replacement) {
    must(strlen((char*)src)==*n,"text only");char *at=strstr((char*)src,old);
    must(at&&strstr(at+strlen(old),old)==NULL,"exact one configuration token");
    size_t a=(size_t)(at-(char*)src),o=strlen(old),r=strlen(replacement),nn=*n-o+r;
    unsigned char *out=malloc(nn+1);must(out!=NULL,"replace allocation");
    memcpy(out,src,a);memcpy(out+a,replacement,r);memcpy(out+a+r,src+a+o,*n-a-o);
    out[nn]=0;free(src);*n=nn;return out;
}
static void job(char *const av[],const char *redirect) {
    char *const env[]={"PATH=/app:/system/bin","TMPDIR=" WORK,NULL};
    pid_t pid,got;int rc,status=0;posix_spawn_file_actions_t actions,*a=NULL;
    if(redirect){
        rc=posix_spawn_file_actions_init(&actions);must(rc==0,"actions init");a=&actions;
        rc=posix_spawn_file_actions_addopen(a,STDOUT_FILENO,redirect,O_WRONLY|O_CREAT|O_EXCL,0600);must(rc==0,"actions output");
    }
    rc=posix_spawn(&pid,av[0],a,NULL,av,env);if(a)must(posix_spawn_file_actions_destroy(a)==0,"actions destroy");
    if(rc){errno=rc;must(0,av[0]);}do{got=waitpid(pid,&status,0);}while(got<0&&errno==EINTR);
    if(got!=pid||!WIFEXITED(status)||WEXITSTATUS(status)!=0){
        fprintf(stderr,"[PBC-ZLIB-SOURCE] child %s failed status=%d\n",av[0],status);exit(1);
    }
}
int main(void) {
    must(mkdir(WORK,0700)==0,"fresh work");
    char src[180],dst[180],obj[15][180];
    for(size_t i=0;i<sizeof units/sizeof units[0];i++){
        path(src,sizeof src,SRC,units[i],".c");path(dst,sizeof dst,WORK,units[i],".c");cp(src,dst);
    }
    for(size_t i=0;i<sizeof headers/sizeof headers[0];i++){
        path(src,sizeof src,SRC,headers[i],"");path(dst,sizeof dst,WORK,headers[i],"");cp(src,dst);
    }
    size_t n; unsigned char *text=read_file(SRC "/zconf.h",&n);
    text=replace_once(text,&n,"#if HAVE_UNISTD_H-0     /* may be set to #if 1 by ./configure */","#if 1     /* was set to #if 1 by ./configure */");
    text=replace_once(text,&n,"#if HAVE_STDARG_H-0     /* may be set to #if 1 by ./configure */","#if 1     /* was set to #if 1 by ./configure */");
    write_file(WORK "/zconf.h",text,n);free(text);
    text=read_file(SRC "/zlib.pc.in",&n);
    static const char *const tokens[][2]={{"@prefix@","/system"},{"@exec_prefix@","${prefix}"},{"@libdir@","${exec_prefix}/lib"},{"@sharedlibdir@","${libdir}"},{"@includedir@","${prefix}/include"},{"@VERSION@","1.4"}};
    for(size_t i=0;i<sizeof tokens/sizeof tokens[0];i++)text=replace_once(text,&n,tokens[i][0],tokens[i][1]);
    write_file(WORK "/zlib.pc",text,n);free(text);
    for(size_t i=0;i<sizeof units/sizeof units[0];i++){
        path(src,sizeof src,WORK,units[i],".c");path(obj[i],sizeof obj[i],WORK,units[i],".o");
        char *av[]={CLANG,"--no-default-config","--target=x86_64-unknown-dunit",SDK,RES,"-O2","-ffunction-sections","-fdata-sections","-fPIC","-D_LARGEFILE64_SOURCE=1","-DHAVE_HIDDEN","-c",src,"-o",obj[i],NULL};
        job(av,NULL);elf(obj[i],ET_REL);printf("[PBC-ZLIB-SOURCE] native object %s PASS\n",units[i]);fflush(stdout);
    }
    // Dunit native spawn has a 16-argument ABI; two deterministic archive
    // updates preserve the exact upstream order without changing that ABI.
    char *ar_first[13]={AR,"rcsD",WORK "/libz.a"};
    char *ar_rest[10]={AR,"rcsD",WORK "/libz.a"};
    for(size_t i=0;i<9;i++)ar_first[i+3]=obj[i];
    for(size_t i=0;i<6;i++)ar_rest[i+3]=obj[i+9];
    job(ar_first,NULL);job(ar_rest,NULL);
    char *list[]={AR,"t",WORK "/libz.a",NULL};job(list,WORK "/members.txt");
    static const char member_list[]="adler32.o\ncrc32.o\ndeflate.o\ninfback.o\ninffast.o\ninflate.o\ninftrees.o\ntrees.o\nzutil.o\ncompress.o\nuncompr.o\ngzclose.o\ngzlib.o\ngzread.o\ngzwrite.o\n";
    text=read_file(WORK "/members.txt",&n);must(n==sizeof member_list-1&&!memcmp(text,member_list,n),"exact archive members");free(text);
    puts("[PBC-ZLIB-SOURCE] fifteen native deterministic archive members PASS");fflush(stdout);
    char *link[]={CLANG,"--no-default-config","--target=x86_64-unknown-dunit",SDK,RES,"-O2","-D_LARGEFILE64_SOURCE=1","-I" WORK,SRC "/example.c",WORK "/libz.a","-o",WORK "/example",NULL};
    job(link,NULL);elf(WORK "/example",ET_EXEC);
    char *run[]={WORK "/example",WORK "/example.gz",NULL};job(run,NULL);
    puts("[PBC-ZLIB-SOURCE] unmodified upstream example native exit=0");fflush(stdout);
    static const char *dirs[]={STAGE,PKG,PKG "/system",PKG "/system/include",PKG "/system/lib",PKG "/system/lib/pkgconfig",PKG "/system/share",PKG "/system/share/licenses",PKG "/system/share/licenses/zlib"};
    for(size_t i=0;i<sizeof dirs/sizeof dirs[0];i++)must(mkdir(dirs[i],0700)==0,"fresh stage directory");
    cp(WORK "/libz.a",PKG "/system/lib/libz.a");cp(WORK "/zconf.h",PKG "/system/include/zconf.h");
    cp(WORK "/zlib.h",PKG "/system/include/zlib.h");cp(WORK "/zlib.pc",PKG "/system/lib/pkgconfig/zlib.pc");
    cp(SRC "/LICENSE",PKG "/system/share/licenses/zlib/LICENSE");
    puts("[PBC-ZLIB-SOURCE] five fresh artifacts fsynced and reread; no activation");return 0;
}
