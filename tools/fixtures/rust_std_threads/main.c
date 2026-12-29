#define _POSIX_C_SOURCE 200809L
#include <stddef.h>
#include <stdint.h>
#include <pthread.h>
#include <errno.h>
#include <stdio.h>
#include <string.h>
_Static_assert(sizeof(pthread_t)==8 && sizeof(pthread_key_t)==4,"native pthread and key");
_Static_assert(sizeof(pthread_attr_t)==56 && _Alignof(pthread_attr_t)==8,"native pthread attr");
_Static_assert(sizeof(pthread_mutex_t)==40 && _Alignof(pthread_mutex_t)==8,"native pthread mutex");
_Static_assert(sizeof(pthread_cond_t)==48 && _Alignof(pthread_cond_t)==8,"native pthread cond");
_Static_assert(EBUSY==16 && EINVAL==22,"native errno values");
extern int rust_threads_witness(void);
int main(void) {
    pthread_mutex_t m=PTHREAD_MUTEX_INITIALIZER;
    pthread_cond_t cv=PTHREAD_COND_INITIALIZER;
    unsigned char zero[56]={0};
    if(memcmp(&m,zero,sizeof m)||memcmp(&cv,zero,sizeof cv)) return 90;
    int rc=rust_threads_witness();
    if(rc) { printf("[RUST-STD-THREADS] subtest=%d\n",rc); return rc; }
    puts("[RUST-STD-THREADS] native pthread spawn/join, mutex contention, condvar wake, TLS isolation/two destructor rounds");
    return 0;
}
