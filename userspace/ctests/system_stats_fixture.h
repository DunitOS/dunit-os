#ifndef DUNIT_SYSTEM_STATS_FIXTURE_H
#define DUNIT_SYSTEM_STATS_FIXTURE_H

#include <dunit/syscall.h>
#include <stdint.h>
#include <unistd.h>

/* The existing GetSystemStats layout mirrored by userspace/libdunit. */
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

static inline long dunit_get_stats(struct dunit_system_stats *out)
{
    return syscall(SYS_GET_SYSTEM_STATS, out);
}

#endif
