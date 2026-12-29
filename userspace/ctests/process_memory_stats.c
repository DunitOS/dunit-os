#define _GNU_SOURCE
#include <dunit/process_memory.h>
#include <errno.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>

_Static_assert(sizeof(struct dunit_process_memory_v1) == 40, "wire size");
#define CHECK(x) do { if (!(x)) { printf("[SELF-MEM] FAIL line=%d errno=%d\n", __LINE__, errno); return 1; } } while (0)

static long snapshot(struct dunit_process_memory_v1 *out, size_t size, unsigned version)
{
    return syscall(SYS_PROCESS_MEMORY_STATS, out, (long)size, (long)version, 0L, 0L, 0L);
}

static int valid(const struct dunit_process_memory_v1 *s)
{
    return s->version == 1 && s->size == sizeof *s && s->owned_bytes > 0 &&
        s->owned_bytes % 4096 == 0 && s->borrowed_bytes % 4096 == 0 &&
        s->inaccessible_bytes % 4096 == 0 && s->page_table_bytes % 4096 == 0 &&
        s->page_table_bytes >= 4096 && s->inaccessible_bytes <= s->owned_bytes + s->borrowed_bytes;
}

static struct dunit_process_memory_v1 worker_stats;
static long worker_result;

static void *worker(void *unused)
{
    (void)unused;
    worker_result = snapshot(&worker_stats, sizeof worker_stats, 1);
    return 0;
}

int main(void)
{
    struct dunit_process_memory_v1 before, during, protected, after, wrong, saved;
    memset(&before, 0, sizeof before); memset(&during, 0, sizeof during);
    memset(&protected, 0, sizeof protected); memset(&after, 0, sizeof after);
    memset(&wrong, 0x5a, sizeof wrong); saved = wrong;
    CHECK(syscall(SYS_ABI_QUERY, 2L, (long)SYS_PROCESS_MEMORY_STATS, 0L, 0L, 0L, 0L) == 1);
    CHECK(snapshot(&before, sizeof before, 1) == 0 && valid(&before));
    CHECK(snapshot(&wrong, sizeof wrong, 2) == -1 && errno == EINVAL && !memcmp(&saved, &wrong, sizeof wrong));
    CHECK(snapshot(&wrong, sizeof wrong - 1, 1) == -1 && errno == EINVAL && !memcmp(&saved, &wrong, sizeof wrong));
    volatile unsigned char *p = mmap(0, 3 * 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    CHECK(p != MAP_FAILED);
    p[0] = 1; p[4096] = 2; p[8192] = 3;
    CHECK(snapshot(&during, sizeof during, 1) == 0 && valid(&during));
    CHECK(during.owned_bytes == before.owned_bytes + 3 * 4096);
    CHECK(during.borrowed_bytes == before.borrowed_bytes);
    CHECK(mprotect((void *)(p + 4096), 4096, PROT_NONE) == 0);
    CHECK(snapshot(&protected, sizeof protected, 1) == 0 && valid(&protected));
    CHECK(protected.owned_bytes == during.owned_bytes && protected.borrowed_bytes == during.borrowed_bytes);
    CHECK(protected.inaccessible_bytes == during.inaccessible_bytes + 4096);
    CHECK(munmap((void *)p, 3 * 4096) == 0);
    CHECK(snapshot(&after, sizeof after, 1) == 0 && valid(&after));
    CHECK(after.owned_bytes == before.owned_bytes && after.borrowed_bytes == before.borrowed_bytes);
    CHECK(after.inaccessible_bytes == before.inaccessible_bytes);
    pthread_t thread;
    CHECK(pthread_create(&thread, 0, worker, 0) == 0);
    CHECK(pthread_join(thread, 0) == 0);
    CHECK(worker_result == 0 && valid(&worker_stats));
    CHECK(worker_stats.owned_bytes >= before.owned_bytes);
    puts("[SELF-MEM] nonleader thread sees current process owner PASS");
    puts("[SELF-MEM] actual owned delta=12288 inaccessible delta=4096 release=0 PASS");
    puts("[SELF-MEM] version and size refusal preserved output PASS");
    return 0;
}
