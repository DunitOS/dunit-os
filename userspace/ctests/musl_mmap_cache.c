#define _GNU_SOURCE
#include <dunit/syscall.h>
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <spawn.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/wait.h>
#include <unistd.h>

#define CHECK(x)                                                                 \
    do {                                                                         \
        if (!(x)) {                                                              \
            printf("[MMAP-CACHE] FAIL line=%d errno=%d\n", __LINE__, errno);     \
            return 1;                                                            \
        }                                                                        \
    } while (0)

static const char *TEST_PATH = "/tmp/mc_test_file";

static int test_restore_file_protection(void) {
    const size_t page = 4096;
    int fd = open(TEST_PATH, O_RDONLY);
    CHECK(fd >= 0);
    volatile unsigned char *shared = mmap(NULL, 3 * page, PROT_READ, MAP_SHARED, fd, 0);
    unsigned char *priv = mmap(NULL, 2 * page, PROT_NONE, MAP_PRIVATE, fd, page);
    CHECK(shared != MAP_FAILED && priv != MAP_FAILED && close(fd) == 0);

    /* Start with one resident shared page and one still untouched. */
    CHECK(shared[0] == 0x11);
    CHECK(mprotect((void *)shared, 2 * page, PROT_NONE) == 0);
    CHECK(mprotect((void *)shared, 2 * page, PROT_NONE) == 0);
    CHECK(mprotect((void *)shared, 2 * page, PROT_READ) == 0);
    CHECK(shared[0] == 0x11 && shared[page] == 0x22 && shared[2 * page] == 0x33);

    CHECK(mprotect(priv, 2 * page, PROT_READ) == 0);
    CHECK(priv[0] == 0x22 && priv[page] == 0x33);
    CHECK(mprotect(priv, 2 * page, PROT_NONE) == 0);
    CHECK(mprotect(priv, 2 * page, PROT_READ | PROT_WRITE) == 0);
    CHECK(priv[0] == 0x22 && priv[page] == 0x33);
    priv[0] = 0xAA;
    CHECK(priv[0] == 0xAA && shared[page] == 0x22);
    CHECK(munmap((void *)shared, 3 * page) == 0 && munmap(priv, 2 * page) == 0);
    puts("[MMAP-CACHE] shared and private protection restored from PROT_NONE OK");
    return 0;
}

static int test_cow_protection_across_hole(void) {
    int fd = open(TEST_PATH, O_RDONLY);
    CHECK(fd >= 0);
    unsigned char *pr = mmap(NULL, 12288, PROT_READ, MAP_PRIVATE, fd, 0);
    CHECK(pr != MAP_FAILED && close(fd) == 0);
    CHECK(munmap(pr + 4096, 4096) == 0);
    CHECK(mprotect(pr, 12288, PROT_READ | PROT_WRITE) == -1 && errno == EINVAL);
    CHECK(pr[0] == 0x11 && pr[8192] == 0x33);
    CHECK(mprotect(pr + 8192, 4096, PROT_READ | PROT_WRITE) == 0);
    pr[8192] = 0xCC;
    CHECK(pr[0] == 0x11 && pr[8192] == 0xCC);
    CHECK(munmap(pr, 4096) == 0 && munmap(pr + 8192, 4096) == 0);
    puts("[MMAP-CACHE] cow hole rejection preserves surrounding mappings OK");
    return 0;
}

static int test_cow_out_of_memory(void) {
    int fd = open(TEST_PATH, O_RDONLY);
    CHECK(fd >= 0);
    volatile unsigned char *pr = mmap(NULL, 12288, PROT_READ, MAP_PRIVATE, fd, 0);
    CHECK(pr != MAP_FAILED);
    CHECK(close(fd) == 0);
    CHECK(pr[0] == 0x11 && pr[4096] == 0x22 && pr[8192] == 0x33);

    /* Hold PMM frames through SharedVmCreate, which can report ENOMEM
       without faulting the process. Leave the three file pages mapped. */
    const size_t sizes[] = {64u << 20, 4u << 20, 256u << 10, 16u << 10, 4096};
    long held[256];
    size_t count = 0;
    for (size_t i = 0; i < sizeof(sizes) / sizeof(sizes[0]); i++) {
        for (;;) {
            long id = syscall(SYS_SHARED_VM_CREATE, sizes[i]);
            if (id < 0) {
                CHECK(errno == ENOMEM);
                break;
            }
            CHECK(count < sizeof(held) / sizeof(held[0]));
            held[count++] = id;
        }
    }
    CHECK(mprotect((void *)(pr + 4096), 4096, PROT_READ | PROT_WRITE) == -1 && errno == ENOMEM);
    CHECK(pr[0] == 0x11 && pr[4096] == 0x22 && pr[8192] == 0x33);
    while (count > 0) {
        CHECK(syscall(SYS_SHARED_VM_CLOSE, held[--count]) == 0);
    }
    CHECK(mprotect((void *)(pr + 4096), 4096, PROT_READ | PROT_WRITE) == 0);
    pr[4096] = 0xBB;
    CHECK(pr[0] == 0x11 && pr[4096] == 0xBB && pr[8192] == 0x33);
    CHECK(munmap((void *)pr, 12288) == 0);
    puts("[MMAP-CACHE] cow ENOMEM preserves data and allows retry OK");
    return 0;
}

int main(int argc, char **argv) {
    if (argc > 1 && !strcmp(argv[1], "child")) {
        int fd = open(TEST_PATH, O_RDONLY);
        CHECK(fd >= 0);
        unsigned char *sh = mmap(NULL, 12288, PROT_READ, MAP_SHARED, fd, 0);
        unsigned char *pr = mmap(NULL, 12288, PROT_READ, MAP_PRIVATE, fd, 0);
        CHECK(sh != MAP_FAILED && pr != MAP_FAILED);
        CHECK(close(fd) == 0);
        CHECK(sh[0] == 0x11 && sh[4096] == 0x22 && sh[8192] == 0x33);
        CHECK(pr[0] == 0x11 && pr[4096] == 0x22 && pr[8192] == 0x33);
        CHECK(munmap(sh, 12288) == 0 && munmap(pr, 12288) == 0);
        return 17;
    }
    if (argc > 1 && !strcmp(argv[1], "sigsegv")) {
        int fd = open(TEST_PATH, O_RDONLY);
        CHECK(fd >= 0);
        volatile unsigned char *sh = mmap(NULL, 4096, PROT_READ, MAP_SHARED, fd, 0);
        CHECK(sh != MAP_FAILED);
        close(fd);
        (void)sh[0];
        sh[0] = 0x99; /* must trap SIGSEGV */
        return 99;
    }

    int fd = open(TEST_PATH, O_CREAT | O_TRUNC | O_RDWR, 0600);
    CHECK(fd >= 0);
    static unsigned char buf[12288];
    memset(buf, 0x11, 4096);
    memset(buf + 4096, 0x22, 4096);
    memset(buf + 8192, 0x33, 4096);
    size_t wdone = 0;
    while (wdone < sizeof(buf)) {
        ssize_t w = write(fd, buf + wdone, sizeof(buf) - wdone);
        if (w <= 0) {
            printf("[MMAP-CACHE] write ret=%zd errno=%d wdone=%zu\n", w, errno, wdone);
            return 1;
        }
        wdone += (size_t)w;
    }
    CHECK(close(fd) == 0);

    /* 1. Demand-paged MAP_SHARED persists across close(fd), syscall access & split munmap. */
    fd = open(TEST_PATH, O_RDONLY);
    CHECK(fd >= 0);
    unsigned char *sh = mmap(NULL, sizeof(buf), PROT_READ, MAP_SHARED, fd, 0);
    CHECK(sh != MAP_FAILED);
    CHECK(close(fd) == 0);

    /* Fault page 0 & 2, leave page 1 unfaulted, then feed page 1 into pipe write(). */
    CHECK(sh[0] == 0x11 && sh[8192] == 0x33);
    int p[2];
    CHECK(pipe(p) == 0);
    CHECK(write(p[1], sh + 4096, 16) == 16);
    unsigned char pbuf[16] = {0};
    CHECK(read(p[0], pbuf, 16) == 16 && pbuf[0] == 0x22 && pbuf[15] == 0x22);
    CHECK(close(p[0]) == 0 && close(p[1]) == 0);

    /* Split middle page out of lazy VMA cleanly; ends stay mapped & valid. */
    CHECK(munmap(sh + 4096, 4096) == 0);
    CHECK(sh[0] == 0x11 && sh[8192] == 0x33);

    /* Read-only MAP_SHARED rejects mprotect(PROT_WRITE), writable MAP_SHARED, and ANONYMOUS. */
    CHECK(mprotect(sh, 4096, PROT_READ | PROT_WRITE) == -1);
    CHECK(mmap(NULL, 4096, PROT_READ, MAP_SHARED | MAP_ANONYMOUS, -1, 0) == MAP_FAILED);
    fd = open(TEST_PATH, O_RDWR);
    CHECK(fd >= 0);
    CHECK(mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0) == MAP_FAILED);
    CHECK(close(fd) == 0);
    CHECK(munmap(sh, 4096) == 0 && munmap(sh + 8192, 4096) == 0);
    puts("[MMAP-CACHE] demand/split/shared-ro OK");

    /* 2. Cross-process cache sharing via posix_spawn. */
    char *cargs[] = {"musl_mmap_cache", "child", NULL};
    pid_t pids[2];
    for (int i = 0; i < 2; i++) {
        CHECK(posix_spawn(&pids[i], "/app/musl_mmap_cache", NULL, NULL, cargs, NULL) == 0);
    }
    for (int i = 0; i < 2; i++) {
        int st = 0;
        CHECK(waitpid(pids[i], &st, 0) == pids[i] && WIFEXITED(st) && WEXITSTATUS(st) == 17);
    }
    puts("[MMAP-CACHE] cross-process sharing OK");

    /* 3. CoW break on MAP_PRIVATE + mprotect(PROT_WRITE) never dirties MAP_SHARED cache. */
    fd = open(TEST_PATH, O_RDONLY);
    CHECK(fd >= 0);
    unsigned char *pr = mmap(NULL, 4096, PROT_READ, MAP_PRIVATE, fd, 0);
    CHECK(pr != MAP_FAILED && pr[0] == 0x11);
    CHECK(mprotect(pr, 4096, PROT_READ | PROT_WRITE) == 0);
    pr[0] = 0xAA;
    unsigned char *sh2 = mmap(NULL, 4096, PROT_READ, MAP_SHARED, fd, 0);
    CHECK(sh2 != MAP_FAILED && sh2[0] == 0x11 && pr[0] == 0xAA);
    CHECK(close(fd) == 0);
    CHECK(munmap(pr, 4096) == 0 && munmap(sh2, 4096) == 0);
    puts("[MMAP-CACHE] cow mprotect isolation OK");
    CHECK(test_cow_out_of_memory() == 0);
    CHECK(test_cow_protection_across_hole() == 0);
    CHECK(test_restore_file_protection() == 0);

    /* 4. Write invalidation ensures fresh mappings never observe stale cached pages. */
    fd = open(TEST_PATH, O_RDWR);
    CHECK(fd >= 0);
    unsigned char wbyte = 0x77;
    CHECK(write(fd, &wbyte, 1) == 1);
    unsigned char *sh3 = mmap(NULL, 4096, PROT_READ, MAP_SHARED, fd, 0);
    CHECK(sh3 != MAP_FAILED && sh3[0] == 0x77 && sh3[1] == 0x11);
    CHECK(close(fd) == 0 && munmap(sh3, 4096) == 0);
    puts("[MMAP-CACHE] write invalidation OK");

    /* 5. SIGSEGV on write fault to read-only MAP_SHARED page. */
    char *sargs[] = {"musl_mmap_cache", "sigsegv", NULL};
    pid_t spid = 0;
    CHECK(posix_spawn(&spid, "/app/musl_mmap_cache", NULL, NULL, sargs, NULL) == 0);
    int sst = 0;
    CHECK(waitpid(spid, &sst, 0) == spid && WIFSIGNALED(sst) && WTERMSIG(sst) == SIGSEGV);
    puts("[MMAP-CACHE] sigsegv protection OK");

    CHECK(unlink(TEST_PATH) == 0);
    puts("[MMAP-CACHE] DONE");
    return 0;
}
