#include <dlfcn.h>
#include <stdio.h>
#include <string.h>
#include <stdint.h>

#include "system_ldso_fixture.h"

extern int dep_copy_value;
extern int (*const dep_relro_fn)(int);
int dep_compute(int x);
void dep_expect_plugin_fini(void);

int main(int argc, char **argv)
{
    if (argc > 1 && !strcmp(argv[1], "relro-fault")) {
        volatile uintptr_t *ro = (volatile uintptr_t *)(uintptr_t)&dep_relro_fn;
        if (argc == 3 && !strcmp(argv[2], SYSTEM_LDSO_ARG)) {
            // Confirm the relocated slot was readable before expecting a
            // protection fault, so an unmapped companion cannot pass.
            if (!*ro || dep_relro_fn(4) != 13) {
                puts("[LDSO] FAIL installed RELRO slot contents");
                return 1;
            }
            puts("[SYSTEM-LDSO] RELRO child read its relocated slot");
            if (fflush(stdout) != 0)
                return 1;
        }
        *ro = 0x1234;
        puts("[LDSO] FAIL relro-fault unexpectedly writable");
        return 1;
    }
    if (argc > 1 && !strcmp(argv[1], "fini-order")) {
        void *h = dlopen("libdunit_test_plugin.so", RTLD_NOW);
        if (!h) {
            puts("[LDSO] FAIL fini-order dlopen");
            return 1;
        }
        dep_expect_plugin_fini();
        return 0;
    }
    if (dep_copy_value != 77 || dep_compute(6) != 96) {
        printf("[LDSO] FAIL nopie copy=%d compute=%d\n", dep_copy_value, dep_compute(6));
        return 1;
    }
    puts("[LDSO] ET_EXEC PT_INTERP + R_X86_64_COPY PASS");
    return 0;
}
