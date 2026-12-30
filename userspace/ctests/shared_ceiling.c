#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>
#include <sys/mman.h>
#include <errno.h>
#define H_CREATE 56
#define H_MAP 47
#define H_DUP 48
#define H_CLOSE 50
#define H_LEN 58
#define RIGHT_READ 1
#define RIGHT_MAP 4

int main(void) {
    long owner=syscall(H_CREATE,8192);
    if(owner<=0||syscall(H_LEN,owner)!=8192)return 1;
    long attenuated=syscall(H_DUP,owner,RIGHT_READ|RIGHT_MAP);
    if(attenuated<=0)return 2;
    long w=syscall(H_MAP,owner,0,8192),r=syscall(H_MAP,attenuated,0,8192);
    if(w<=0||r<=0||w==r)return 3;
    unsigned char *rw=(unsigned char*)(uintptr_t)w;
    const unsigned char *ro=(const unsigned char*)(uintptr_t)r;
    for(size_t i=0;i<8192;++i)rw[i]=(unsigned char)((i*13+7)%251);
    if(memcmp(rw,ro,8192))return 4;
    if(mprotect((void*)ro,8192,PROT_NONE)||mprotect((void*)ro,8192,PROT_READ))return 5;
    if(memcmp(rw,ro,8192))return 6;
    if(mprotect(rw,8192,PROT_READ)||mprotect(rw,8192,PROT_READ|PROT_WRITE))return 7;
    rw[4097]=42;if(ro[4097]!=42)return 8;
    puts("SHARED_CEILING_VALID_RESTORATION_PASS");
    /* Check the post-fix defensive return in our own synthetic mappings.
       No unauthorized writes or execution are attempted. */
    if(mprotect((void*)ro,8192,PROT_READ|PROT_WRITE)!=-1||errno!=EINVAL)return 9;
    if(mprotect(rw,4096,PROT_READ|PROT_EXEC)!=-1||errno!=EINVAL)return 10;
    if(memcmp(rw,ro,8192))return 11;
    if(syscall(H_CLOSE,attenuated)||syscall(H_CLOSE,owner))return 12;
    if(ro[4097]!=42)return 13;
    if(mprotect((void*)ro,4096,PROT_NONE)||mprotect((void*)ro,4096,PROT_READ))return 14;
    if(mprotect((void*)ro,4096,PROT_READ|PROT_WRITE)!=-1||errno!=EINVAL)return 15;
    puts("SHARED_CEILING_OWNED_POLICY_PASS");
    if(munmap((void*)ro,4096)||munmap((void*)(ro+4096),4096)||munmap(rw,8192))return 16;
    puts("SHARED_CEILING_LIFETIME_PASS");
    return 0;
}
