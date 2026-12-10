#include "disk_fixture_files.h"
#include "disk_pressure_fixture.h"

static const unsigned char payload[DISK_PRESSURE_PAYLOAD_BYTES] = {
    [0 ... DISK_PRESSURE_PAYLOAD_BYTES / 2 - 1] = DISK_PRESSURE_DSO_FIRST_BYTE,
    [DISK_PRESSURE_PAYLOAD_BYTES / 2 ... DISK_PRESSURE_PAYLOAD_BYTES - 1] = DISK_PRESSURE_DSO_LAST_BYTE,
};

uint64_t disk_pressure_dso_hash(void)
{
    return disk_hash(FIXTURE_FNV_OFFSET, payload, sizeof payload);
}
