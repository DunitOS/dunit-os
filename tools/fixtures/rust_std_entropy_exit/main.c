#define _GNU_SOURCE
#include <errno.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/random.h>
#include <sys/types.h>
_Static_assert(EAGAIN==11&&EINTR==4&&EIO==5,"native errno values");
_Static_assert(sizeof(ssize_t)==8&&sizeof(size_t)==8&&sizeof(unsigned)==4,"native getrandom ABI");
_Static_assert(_Generic(&getrandom,ssize_t(*)(void*,size_t,unsigned):1,default:0),"native getrandom signature");
extern int rust_entropy_witness(int ready);
extern _Noreturn void rust_exit_witness(int status);
static void on_exit_callback(void){puts("[RUST-STD-ENTROPY-EXIT] actual musl atexit callback");}
int main(int argc,char**argv){
 if(argc!=2)return 90;
 if(strcmp(argv[1],"exit")==0){if(atexit(on_exit_callback)!=0)return 91;puts("[RUST-STD-ENTROPY-EXIT] calling native exit status=37");rust_exit_witness(37);}
 int ready=strcmp(argv[1],"ready")==0;
 if(!ready&&strcmp(argv[1],"unavailable")!=0)return 92;
 int rc=rust_entropy_witness(ready);
 if(rc){printf("[RUST-STD-ENTROPY-EXIT] subtest=%d\n",rc);return rc;}
 puts(ready?"[RUST-STD-ENTROPY-EXIT] trusted bulk=9000 guard=clean empty=ok":"[RUST-STD-ENTROPY-EXIT] unavailable EAGAIN unchanged empty=ok");return 0;
}
