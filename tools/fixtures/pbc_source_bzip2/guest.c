#define _POSIX_C_SOURCE 200809L
#include <elf.h>
#include <errno.h>
#include <fcntl.h>
#include <spawn.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>
#ifdef PBC_SEALED_TOOLCHAIN
#define CLANG "/system/libexec/pbc-tools/clang"
#define AR "/system/libexec/pbc-tools/llvm-ar"
#define SDK "--sysroot=/system/libexec/pbc-context/clang-sdk"
#define RESOURCE "-resource-dir=/system/libexec/pbc-context/clang-res"
#define TOOLPATH "PATH=/system/libexec/pbc-tools"
#else
#define CLANG "/app/clang"
#define AR "/app/llvm-ar"
#define SDK "--sysroot=/clang-sdk"
#define RESOURCE "-resource-dir=/clang-res"
#define TOOLPATH "PATH=/app:/system/bin"
#endif
#ifdef PBC_INSTALLED_SOURCE
#define SRC "/tmp/bzip2-src"
#else
#define SRC "/bzip2-src"
#endif
#define OUT "/tmp/pbc-build-bzip2"
#define PKG OUT "/bzip2"
static const char *units[]={"blocksort","huffman","crctable","randtable","compress","decompress","bzlib","bzip2"};
static void fail(const char *s){fprintf(stderr,"[PBC-NATIVE-BUILD] FAIL %s errno=%d\n",s,errno);exit(1);}
static void need(int ok,const char*s){if(!ok)fail(s);}
static void mk(const char*p){need(mkdir(p,0700)==0,p);}
static void join(char*out,size_t cap,const char*a,const char*b){int n=snprintf(out,cap,"%s/%s",a,b);need(n>0&&(size_t)n<cap,"path bound");}
static void named(char*out,size_t cap,const char*dir,const char*stem,const char*ext){int n=snprintf(out,cap,"%s/%s%s",dir,stem,ext);need(n>0&&(size_t)n<cap,"file path bound");}
static void job(const char*dir,char*const av[],const char*redirect){
 char tmp[128];int n=snprintf(tmp,sizeof tmp,"TMPDIR=%s",dir);need(n>0&&(size_t)n<sizeof tmp,"TMPDIR");
 char*const env[]={TOOLPATH,tmp,NULL};pid_t pid,got;int status,rc;
 posix_spawn_file_actions_t actions,*a=NULL;
 if(redirect){rc=posix_spawn_file_actions_init(&actions);if(rc){errno=rc;fail("file actions init");}a=&actions;
  rc=posix_spawn_file_actions_addopen(a,STDOUT_FILENO,redirect,O_WRONLY|O_CREAT|O_EXCL,0600);if(rc){errno=rc;fail("exclusive redirect");}}
 rc=posix_spawn(&pid,av[0],a,NULL,av,env);
 if(a){int destroyed=posix_spawn_file_actions_destroy(a);need(destroyed==0,"file actions destroy");}
 if(rc){errno=rc;fail(av[0]);}
 do{got=waitpid(pid,&status,0);}while(got<0&&errno==EINTR);
 need(got==pid&&WIFEXITED(status),"child exited normally");
 if(WEXITSTATUS(status)!=0){fprintf(stderr,"[PBC-NATIVE-BUILD] child %s exit=%d\n",av[0],WEXITSTATUS(status));fail("child nonzero");}
}
static void elf(const char*path,unsigned type){
 FILE*f=fopen(path,"rb");need(f!=NULL,"ELF open");Elf64_Ehdr h;
 need(fread(&h,1,sizeof h,f)==sizeof h&&!memcmp(h.e_ident,"\177ELF\002\001\001",7)&&h.e_ehsize==sizeof h&&h.e_type==type&&h.e_machine==EM_X86_64&&h.e_version==EV_CURRENT,"ELF target/type");
 if(type==ET_REL)need(h.e_entry==0&&h.e_shentsize==sizeof(Elf64_Shdr)&&h.e_shnum>0,"ET_REL structure");
 if(type==ET_EXEC){need(h.e_entry&&h.e_phentsize==sizeof(Elf64_Phdr)&&h.e_phnum>0&&h.e_phnum<=256&&h.e_phoff<=0x7fffffff&&fseek(f,(long)h.e_phoff,SEEK_SET)==0,"ET_EXEC structure");int rx=0,rw=0,stack=0;
  for(unsigned i=0;i<h.e_phnum;i++){Elf64_Phdr p;need(fread(&p,1,sizeof p,f)==sizeof p,"program header");need(p.p_type!=PT_INTERP&&p.p_type!=PT_DYNAMIC&&!(p.p_type==PT_LOAD&&(p.p_flags&(PF_X|PF_W))==(PF_X|PF_W)),"static non-WX ELF");if(p.p_type==PT_LOAD&&(p.p_flags&PF_X))rx=1;if(p.p_type==PT_LOAD&&(p.p_flags&PF_W))rw=1;if(p.p_type==PT_GNU_STACK&&!(p.p_flags&PF_X))stack=1;}
  need(rx&&rw&&stack,"ELF segment protection");}
 need(fclose(f)==0,"ELF close");
}
static ssize_t rd(int f,void*b,size_t n){ssize_t k;do{k=read(f,b,n);}while(k<0&&errno==EINTR);return k;}
static void wr(int f,const unsigned char*b,size_t n){while(n){ssize_t k;do{k=write(f,b,n);}while(k<0&&errno==EINTR);need(k>0&&(size_t)k<=n,"write");b+=k;n-=(size_t)k;}}
static void full_read(int f,unsigned char*b,size_t n){while(n){ssize_t k=rd(f,b,n);need(k>0&&(size_t)k<=n,"read exact");b+=k;n-=(size_t)k;}}
static void compare(const char*a,const char*b,size_t size){
 int x=open(a,O_RDONLY),y=open(b,O_RDONLY);need(x>=0&&y>=0,"readback open");unsigned char u[4096],v[4096],tail;
 while(size){size_t n=size>sizeof u?sizeof u:size;full_read(x,u,n);full_read(y,v,n);need(!memcmp(u,v,n),"copied bytes mismatch");size-=n;}
 need(rd(x,&tail,1)==0&&rd(y,&tail,1)==0,"readback EOF");need(close(x)==0&&close(y)==0,"readback close");
}
static void copy(const char*src,const char*dst,mode_t mode){
 int in=open(src,O_RDONLY);need(in>=0,"input open");struct stat st;need(fstat(in,&st)==0&&S_ISREG(st.st_mode)&&st.st_size>0&&st.st_size<=4*1024*1024,"input regular bounded size");
 int out=open(dst,O_WRONLY|O_CREAT|O_EXCL,mode);need(out>=0,"exclusive stage output");unsigned char b[4096],tail;size_t left=(size_t)st.st_size;
 while(left){size_t n=left>sizeof b?sizeof b:left;full_read(in,b,n);wr(out,b,n);left-=n;}
 need(rd(in,&tail,1)==0,"source EOF");need(fsync(out)==0,"stage fsync");need(close(out)==0&&close(in)==0,"stage close");compare(src,dst,(size_t)st.st_size);
}
static void archive_check(const char*dir,char*archive){
 FILE*f=fopen(archive,"rb");char magic[8];need(f&&fread(magic,1,8,f)==8&&!memcmp(magic,"!<arch>\n",8)&&fclose(f)==0,"archive magic");
 char list[128];join(list,sizeof list,dir,"members.txt");char*av[]={AR,"t",archive,NULL};job(dir,av,list);
 static const char expected[]="blocksort.o\nhuffman.o\ncrctable.o\nrandtable.o\ncompress.o\ndecompress.o\nbzlib.o\n";
 f=fopen(list,"rb");char out[sizeof expected];need(f&&fread(out,1,sizeof out,f)==sizeof expected-1&&!memcmp(out,expected,sizeof expected-1)&&fgetc(f)==EOF&&fclose(f)==0,"exact archive member order");
}
int main(void){
 char dir[64];int n=snprintf(dir,sizeof dir,"/tmp/bzip2-build-%ld",(long)getpid());need(n>0&&(size_t)n<sizeof dir,"scratch path");mk(dir);
 char obj[8][128],src[128],archive[128],exe[128],witness[128],macro[192];
 join(archive,sizeof archive,dir,"libbz2.a");join(exe,sizeof exe,dir,"bzip2");join(witness,sizeof witness,dir,"witness");
 for(size_t i=0;i<8;i++){named(src,sizeof src,SRC,units[i],".c");named(obj[i],sizeof obj[i],dir,units[i],".o");
  char*av[]={CLANG,"--no-default-config","--target=x86_64-unknown-dunit",SDK,RESOURCE,"-O2","-Wall","-D_FILE_OFFSET_BITS=64","-ffunction-sections","-fdata-sections","-c",src,"-o",obj[i],NULL};job(dir,av,NULL);elf(obj[i],ET_REL);
  char line[96];int printed=snprintf(line,sizeof line,"[PBC-NATIVE-BUILD] native object %s PASS\n",units[i]);need(printed>0&&(size_t)printed<sizeof line,"object marker");wr(STDOUT_FILENO,(const unsigned char*)line,(size_t)printed);}
 char*ar[]={AR,"rcsD",archive,obj[0],obj[1],obj[2],obj[3],obj[4],obj[5],obj[6],NULL};job(dir,ar,NULL);archive_check(dir,archive);
 puts("[PBC-NATIVE-BUILD] native archive seven exact members PASS");fflush(stdout);
 char*link[]={CLANG,"--no-default-config","--target=x86_64-unknown-dunit",SDK,RESOURCE,obj[7],archive,"-o",exe,NULL};job(dir,link,NULL);elf(exe,ET_EXEC);
 puts("[PBC-NATIVE-BUILD] native bzip2 static link PASS");fflush(stdout);
 n=snprintf(macro,sizeof macro,"-DBZIP2_EXE=\"%s\"",exe);need(n>0&&(size_t)n<sizeof macro,"witness path macro");
 char*test_compile[]={CLANG,"--no-default-config","--target=x86_64-unknown-dunit",SDK,RESOURCE,"-O2","-Wall","-I" SRC,macro,SRC "/native_witness.c",archive,"-o",witness,NULL};job(dir,test_compile,NULL);elf(witness,ET_EXEC);
 char*test[]={witness,"stream",NULL};job(dir,test,NULL);puts("[PBC-NATIVE-BUILD] native compiled stream/library witness PASS");fflush(stdout);
 // No persistent writes before all compilation and actual execution checks succeeded.
 for(size_t i=0;i<9;i++){static const char*dirs[]={OUT,PKG,PKG "/app",PKG "/system",PKG "/system/lib",PKG "/system/include",PKG "/system/share",PKG "/system/share/licenses",PKG "/system/share/licenses/bzip2"};mk(dirs[i]);}
 copy(exe,PKG "/app/bzip2",0755);copy(archive,PKG "/system/lib/libbz2.a",0644);copy(SRC "/bzlib.h",PKG "/system/include/bzlib.h",0644);copy(SRC "/LICENSE",PKG "/system/share/licenses/bzip2/LICENSE",0644);
 puts("[PBC-NATIVE-BUILD] four fresh declared artifacts copied, fsynced and reread PASS; volatile candidate, no install or activation");return 0;
}
