#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <spawn.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>

#define CHECK(x)                                                               \
    do {                                                                       \
        if (!(x)) {                                                            \
            printf("[SCALE-OOM] FAIL line=%d errno=%d\n", __LINE__, errno);    \
            return 1;                                                          \
        }                                                                      \
    } while (0)

struct dunit_system_stats {
    uint64_t process_total;
    uint64_t process_prepared;
    uint64_t process_ready;
    uint64_t process_running;
    uint64_t process_blocked;
    uint64_t process_dead;
    uint64_t process_reaped;
    uint64_t pmm_total_bytes;
    uint64_t pmm_free_bytes;
    uint64_t pmm_used_bytes;
    uint64_t heap_total_bytes;
    uint64_t heap_free_bytes;
    uint64_t heap_used_bytes;
    uint64_t heap_free_blocks;
    uint64_t ipc_queue_count;
    uint64_t ipc_queued_messages;
    uint64_t ipc_shared_regions;
    uint64_t ipc_max_queue_messages;
    uint64_t fs_files;
    uint64_t fs_directories;
    uint64_t fs_bytes;
    uint64_t fs_open_handles;
    uint64_t uptime_ticks;
    uint64_t uptime_available;
    uint64_t net_total_nics;
    uint64_t net_supported_nics;
    uint64_t net_mmio_ready_nics;
    uint64_t net_mac_ready_nics;
    uint64_t uptime_hz;
};

static long dunit_get_stats(struct dunit_system_stats *out) {
    long ret;
    __asm__ volatile("syscall"
                     : "=a"(ret)
                     : "a"(26L), "D"(out)
                     : "rcx", "r11", "memory");
    return ret;
}

static int run_oom_child(void) {
    const size_t chunk = 8u << 20;
    for (int iter = 0; iter < 1024; iter++) {
        volatile unsigned char *p = mmap(NULL, chunk, PROT_READ | PROT_WRITE,
                                         MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
        if (p == MAP_FAILED) {
            return 42;
        }
        for (size_t off = 0; off < chunk; off += 4096) {
            p[off] = (unsigned char)(iter + 1);
        }
    }
    return 0;
}

static int run_prot_fault_child(void) {
    volatile unsigned char *p = mmap(NULL, 512u << 10, PROT_NONE,
                                     MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (p == MAP_FAILED) {
        return 1;
    }
    return p[4096];
}

static int test_dunitfs_coalesced_io(void) {
    struct stat st;
    if (stat("/persist", &st) != 0 || !S_ISDIR(st.st_mode)) {
        return 0;
    }
    const char *path = "/persist/_scale_io.bin";
    int fd = open(path, O_CREAT | O_RDWR | O_TRUNC, 0644);
    if (fd < 0) {
        return 0;
    }
    const size_t total = 96u * 1024;
    unsigned char *wbuf = malloc(total);
    unsigned char *rbuf = malloc(total);
    CHECK(wbuf && rbuf);
    for (size_t i = 0; i < total; i++) {
        wbuf[i] = (unsigned char)((i * 131u + (i >> 9)) & 0xFF);
    }
    size_t done = 0;
    while (done < total) {
        size_t step = total - done;
        if (step > 16384) {
            step = 16384;
        }
        ssize_t n = write(fd, wbuf + done, step);
        CHECK(n > 0);
        done += (size_t)n;
    }
    CHECK(fsync(fd) == 0);
    CHECK(close(fd) == 0);

    int rfd = open(path, O_RDONLY);
    CHECK(rfd >= 0);
    memset(rbuf, 0, total);
    done = 0;
    while (done < total) {
        size_t step = (done == 0) ? 3072 : 4096;
        if (done + step > total) {
            step = total - done;
        }
        ssize_t n = read(rfd, rbuf + done, step);
        CHECK(n > 0);
        done += (size_t)n;
    }
    CHECK(memcmp(wbuf, rbuf, total) == 0);
    CHECK(close(rfd) == 0);
    CHECK(unlink(path) == 0);
    free(wbuf);
    free(rbuf);
    printf("[SCALE-OOM] dunitfs coalesced-io OK\n");
    return 0;
}

int main(int argc, char **argv) {
    if (argc > 1 && !strcmp(argv[1], "oom_child")) {
        return run_oom_child();
    }
    if (argc > 1 && !strcmp(argv[1], "prot_fault")) {
        return run_prot_fault_child();
    }

    struct dunit_system_stats st0, st1, st2, st3;
    CHECK(dunit_get_stats(&st0) == 0);
    printf("[SCALE-OOM] pmm_total_mib=%llu pmm_free_mib=%llu\n",
           (unsigned long long)(st0.pmm_total_bytes >> 20),
           (unsigned long long)(st0.pmm_free_bytes >> 20));
    CHECK(st0.pmm_total_bytes > 0 && st0.pmm_free_bytes > (32u << 20));

    /* 1. Large sparse virtual reservation (256 MiB PROT_NONE) + selective mprotect RW + table reclaim. */
    const size_t reserve_sz = 256u << 20;
    unsigned char *big = mmap(NULL, reserve_sz, PROT_NONE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    CHECK(big != MAP_FAILED);
    CHECK(dunit_get_stats(&st1) == 0);
    CHECK(st0.pmm_free_bytes - st1.pmm_free_bytes < (1u << 20));

    CHECK(mprotect(big + (64u << 20), 64u << 20, PROT_READ | PROT_WRITE) == 0);
    for (size_t i = 0; i < 8; i++) {
        size_t off = (64u << 20) + i * (4u << 20);
        big[off] = (unsigned char)(0xA0 + i);
    }
    for (size_t i = 0; i < 8; i++) {
        size_t off = (64u << 20) + i * (4u << 20);
        CHECK(big[off] == (unsigned char)(0xA0 + i));
    }
    CHECK(dunit_get_stats(&st2) == 0);
    CHECK(st1.pmm_free_bytes > st2.pmm_free_bytes);

    CHECK(munmap(big, reserve_sz) == 0);
    CHECK(dunit_get_stats(&st3) == 0);
    /* Page tables & touched frames must be returned on munmap. */
    CHECK(st3.pmm_free_bytes + 65536 >= st1.pmm_free_bytes);
    printf("[SCALE-OOM] sparse-256m & table-reclaim OK\n");

    /* A full-range protection change must scale with VMAs and populated tables. */
    const size_t sparse_sz = UINT64_C(1) << 40;
    unsigned char *sparse = mmap(NULL, sparse_sz, PROT_NONE,
                                 MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    CHECK(sparse != MAP_FAILED);
    CHECK(mprotect(sparse, sparse_sz, PROT_READ | PROT_WRITE) == 0);
    sparse[0] = 0x43;
    sparse[sparse_sz - 1] = 0x74;
    CHECK(mprotect(sparse, sparse_sz, PROT_READ) == 0);
    CHECK(sparse[0] == 0x43 && sparse[sparse_sz - 1] == 0x74);
    CHECK(sparse[sparse_sz / 2] == 0);
    CHECK(munmap(sparse, sparse_sz) == 0);
    CHECK(dunit_get_stats(&st2) == 0);
    CHECK(st2.pmm_free_bytes + 65536 >= st3.pmm_free_bytes);
    printf("[SCALE-OOM] sparse-1t protect & reclaim OK\n");

    /* 2. Lazy anonymous split munmap + PROT_NONE fault enforcement. */
    unsigned char *anon = mmap(NULL, 1u << 20, PROT_READ | PROT_WRITE,
                               MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    CHECK(anon != MAP_FAILED);
    anon[0] = 0x11;
    anon[768u << 10] = 0x22;
    CHECK(munmap(anon + (256u << 10), 256u << 10) == 0);
    CHECK(anon[0] == 0x11 && anon[768u << 10] == 0x22);
    CHECK(munmap(anon, 256u << 10) == 0);
    CHECK(munmap(anon + (512u << 10), 512u << 10) == 0);

    char *pf_argv[] = {"musl_scale_oom", "prot_fault", NULL};
    pid_t pf_pid = 0;
    int pf_status = 0;
    CHECK(posix_spawn(&pf_pid, "/app/musl_scale_oom", NULL, NULL, pf_argv, NULL) == 0);
    CHECK(waitpid(pf_pid, &pf_status, 0) == pf_pid);
    CHECK(WIFSIGNALED(pf_status) || (WIFEXITED(pf_status) && WEXITSTATUS(pf_status) != 0));
    printf("[SCALE-OOM] anon-lazy split & prot OK\n");

    /* 3. Seed unpinned page cache frames then verify deterministic process OOM recovery. */
    int self_fd = open("/app/musl_scale_oom", O_RDONLY);
    CHECK(self_fd >= 0);
    struct stat self_st;
    CHECK(fstat(self_fd, &self_st) == 0 && self_st.st_size > 0);
    size_t self_map_len = ((size_t)self_st.st_size + 4095u) & ~4095u;
    const volatile unsigned char *ro = mmap(NULL, self_map_len, PROT_READ, MAP_PRIVATE, self_fd, 0);
    CHECK(ro != MAP_FAILED);
    unsigned char acc = 0;
    for (size_t off = 0; off < (size_t)self_st.st_size; off += 4096) {
        acc ^= ro[off];
    }
    (void)acc;
    CHECK(munmap((void *)ro, self_map_len) == 0);
    CHECK(close(self_fd) == 0);

    CHECK(dunit_get_stats(&st1) == 0);
    char *oom_argv[] = {"musl_scale_oom", "oom_child", NULL};
    pid_t oom_pid = 0;
    int oom_status = 0;
    CHECK(posix_spawn(&oom_pid, "/app/musl_scale_oom", NULL, NULL, oom_argv, NULL) == 0);
    CHECK(waitpid(oom_pid, &oom_status, 0) == oom_pid);
    CHECK(WIFSIGNALED(oom_status) || (WIFEXITED(oom_status) && WEXITSTATUS(oom_status) != 0));

    CHECK(dunit_get_stats(&st2) == 0);
    CHECK(st2.pmm_free_bytes + (2u << 20) >= st1.pmm_free_bytes);
    printf("[SCALE-OOM] process oom recovery OK\n");

    if (test_dunitfs_coalesced_io() != 0) {
        return 1;
    }

    printf("[SCALE-OOM] DONE\n");
    return 0;
}
