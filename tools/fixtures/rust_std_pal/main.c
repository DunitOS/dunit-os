#include <errno.h>
#include <pthread.h>
#include <stdio.h>
#include <stdint.h>
#include <unistd.h>
_Static_assert(sizeof(void*) == 8 && sizeof(int)==4 && sizeof(ssize_t)==8, "Dunit LP64 ABI");
_Static_assert(EPERM==1 && ENOENT==2 && EINTR==4 && EIO==5 && E2BIG==7 && EBADF==9 && EAGAIN==11 && ENOMEM==12 && EACCES==13 && EBUSY==16 && EEXIST==17 && EXDEV==18 && ENOTDIR==20 && EISDIR==21 && EINVAL==22 && ENFILE==23 && EMFILE==24 && ETXTBSY==26 && EFBIG==27 && ENOSPC==28 && ESPIPE==29 && EROFS==30 && EMLINK==31 && EPIPE==32 && EDEADLK==35 && ENAMETOOLONG==36 && ENOSYS==38 && ENOTEMPTY==39 && ELOOP==40 && ENOPROTOOPT==92 && EOPNOTSUPP==95 && EADDRINUSE==98 && EADDRNOTAVAIL==99 && ENETDOWN==100 && ENETUNREACH==101 && ECONNABORTED==103 && ECONNRESET==104 && ENOTCONN==107 && ETIMEDOUT==110 && ECONNREFUSED==111 && EHOSTUNREACH==113 && EINPROGRESS==115 && ESTALE==116 && EDQUOT==122,"Dunit exact target errno constants");
extern int rust_pal_test(int, int, int);
extern int rust_pal_errno_set(int);
extern int rust_pal_errno_get(void);
static void *worker(void *unused) {
    (void)unused;
    if (rust_pal_errno_set(EINVAL)!=EINVAL || errno!=EINVAL) return (void*)(uintptr_t)1;
    return (void*)(uintptr_t)0;
}
int main(void) {
    int fd[2], closed[2];
    if(pipe(fd) || pipe(closed)) return 30;
    if(close(closed[0]) || close(closed[1])) return 31;
    int result=rust_pal_test(fd[0],fd[1],closed[0]);
    if(result) { printf("[RUST-STD-PAL] subtest=%d\n",result); return result; }
    if(errno!=EINTR) return 32;
    if(close(fd[0])||close(fd[1])) return 33;
    if(rust_pal_errno_set(ENOMEM)!=ENOMEM) return 34;
    pthread_t th; void *ret=0;
    if(pthread_create(&th,0,worker,0)) return 35;
    if(pthread_join(th,&ret)||ret||rust_pal_errno_get()!=ENOMEM) return 36;
    puts("[RUST-STD-PAL] allocation zero/grow/shrink/rollback, native UTF-8 pipe, EBADF, strerror and pthread errno exact");
    return 0;
}
