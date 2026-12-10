#define _GNU_SOURCE
#include <dunit/syscall.h>
#include <dlfcn.h>

#include "disk_fixture_files.h"
#include "disk_pressure_fixture.h"

static const unsigned char payload[DISK_PRESSURE_PAYLOAD_BYTES] = {
    [0 ... DISK_PRESSURE_PAYLOAD_BYTES / 2 - 1] = DISK_PRESSURE_ELF_FIRST_BYTE,
    [DISK_PRESSURE_PAYLOAD_BYTES / 2 ... DISK_PRESSURE_PAYLOAD_BYTES - 1] = DISK_PRESSURE_ELF_LAST_BYTE,
};

static int receive(char expected)
{
    char actual;
    return disk_pressure_can_read(STDIN_FILENO) && read(STDIN_FILENO, &actual, 1) == 1
           && actual == expected;
}

int main(void)
{
    uint64_t elf = disk_hash(FIXTURE_FNV_OFFSET, payload, sizeof payload);
    if (write(STDOUT_FILENO, &elf, sizeof elf) != (ssize_t)sizeof elf || !receive('L'))
        return 1;

    void *dso = dlopen(DISK_PRESSURE_DSO_PATH, RTLD_NOW | RTLD_LOCAL);
    if (!dso) {
        fprintf(stderr, "[DISK-PRESSURE] FAIL dlopen %s\n", dlerror());
        return 1;
    }
    uint64_t (*hash)(void) = (uint64_t (*)(void))dlsym(dso, "disk_pressure_dso_hash");
    Dl_info info = {0};
    int ok = hash && dladdr((void *)hash, &info) && !strcmp(info.dli_fname, DISK_PRESSURE_DSO_PATH);
    if (ok) {
        uint64_t actual = hash();
        ok = syscall(SYS_DEBUG_LOG, 10L, 0L) == 0
             && write(STDOUT_FILENO, &actual, sizeof actual) == (ssize_t)sizeof actual && receive('X');
    }
    if (dlclose(dso) != 0)
        ok = 0;
    return ok ? 0 : 1;
}
