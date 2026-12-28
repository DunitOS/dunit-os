#define _GNU_SOURCE
#include <dunit/abi_query.h>
#include <unistd.h>
#include <stdio.h>

int main(void) {
    long id = syscall(SYS_ABI_QUERY, DUNIT_ABI_QUERY_PROCESS_LINEAGE, DUNIT_PROCESS_LINEAGE_VERSION_V1);
    long ordinary = syscall(SYS_ABI_QUERY, DUNIT_ABI_QUERY_PROCESS_LAUNCH, DUNIT_PROCESS_LAUNCH_VERSION_V1);
    if (id <= 0 || ordinary != DUNIT_PROCESS_LAUNCH_ORDINARY) {
        puts("[LINEAGE-FAIL] native spawn peer principal");
        return 1;
    }
    printf("[LINEAGE-PEER] id=%ld ordinary=1\n", id);
    return 0;
}
