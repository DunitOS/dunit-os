#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>
#include <sys/mman.h>
#define VM_CREATE 36
#define VM_MAP 37
#define VM_CLOSE 38
#define H_CREATE 56
#define H_MAP 47
#define H_CLOSE 50

int main(void) {
    long own=syscall(VM_CREATE,4096);
    if(own<=0)return 1;
    long la=syscall(VM_MAP,own,0,3),lb=syscall(VM_MAP,own,0,1);
    if(la<=0||lb<=0||la==lb)return 2;
    unsigned char *legacy_a=(unsigned char*)(uintptr_t)la;
    const unsigned char *legacy_b=(const unsigned char*)(uintptr_t)lb;
    for(size_t i=0;i<4096;++i)legacy_a[i]=(i*9+1)%251;
    if(memcmp(legacy_a,legacy_b,4096))return 3;
    if(syscall(VM_CLOSE,own))return 4;
    if(legacy_b[3999]!=legacy_a[3999])return 5;
    if(munmap(legacy_a,4096)||munmap((void*)legacy_b,4096))return 6;
    puts("SHARED_ORIGIN_AUTHORIZED_LEGACY_PASS");
    long handle=syscall(H_CREATE,4096);
    if(handle<=0)return 7;
    long ha=syscall(H_MAP,handle,0,4096),hb=syscall(H_MAP,handle,0,4096);
    if(ha<=0||hb<=0||ha==hb)return 8;
    unsigned char *cap_a=(unsigned char*)(uintptr_t)ha;
    const unsigned char *cap_b=(const unsigned char*)(uintptr_t)hb;
    for(size_t i=0;i<4096;++i)cap_a[i]=(i*5+19)%251;
    if(memcmp(cap_a,cap_b,4096))return 9;
    if(syscall(H_CLOSE,handle))return 10;
    if(memcmp(cap_a,cap_b,4096)||munmap(cap_a,4096)||munmap((void*)cap_b,4096))return 11;
    puts("SHARED_ORIGIN_AUTHORIZED_CAPABILITY_PASS");
    return 0;
}
