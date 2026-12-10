#ifndef DUNIT_DISK_PRESSURE_FIXTURE_H
#define DUNIT_DISK_PRESSURE_FIXTURE_H

#include <poll.h>

#define DISK_PRESSURE_DIR "/persist/disk-pressure"
#define DISK_PRESSURE_WORKER "musl_disk_pressure_worker"
#define DISK_PRESSURE_DSO "libdunit_disk_pressure.so"
#define DISK_PRESSURE_ELF_PATH DISK_PRESSURE_DIR "/" DISK_PRESSURE_WORKER
#define DISK_PRESSURE_DSO_PATH DISK_PRESSURE_DIR "/" DISK_PRESSURE_DSO

enum {
    DISK_PRESSURE_PAYLOAD_BYTES = 2 * 1024 * 1024,
    DISK_PRESSURE_TIMEOUT_MS = 45000,
    DISK_PRESSURE_ELF_FIRST_BYTE = 0x39,
    DISK_PRESSURE_ELF_LAST_BYTE = 0x55,
    DISK_PRESSURE_DSO_FIRST_BYTE = 0x63,
    DISK_PRESSURE_DSO_LAST_BYTE = 0xb2,
};

static inline int disk_pressure_can_read(int fd)
{
    struct pollfd p = { .fd = fd, .events = POLLIN };
    return poll(&p, 1, DISK_PRESSURE_TIMEOUT_MS) == 1 && (p.revents & POLLIN);
}

#endif
