#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <pthread.h>
#include <signal.h>
#include <spawn.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/random.h>
#include <sys/wait.h>
#include <unistd.h>

#include "disk_ldso_fixture.h"
#include "system_ldso_fixture.h"

extern char **environ;
extern int dep_copy_value;
extern int (*const dep_relro_fn)(int);
int dep_compute(int x);
int dep_init_seq(void);
int dep_tls_bump(int delta);
int *dep_copy_addr(void);

#define CHECK(cond)                                                          \
    do {                                                                     \
        if (!(cond)) {                                                       \
            printf("[LDSO] FAIL line=%d errno=%d\n", __LINE__, errno);       \
            return 1;                                                        \
        }                                                                    \
    } while (0)

struct tls_task {
    int (*plugin_tls_add)(int);
    int plug_delta;
    int dep_delta;
    int plug_out;
    int dep_out;
};

static void *tls_worker(void *arg)
{
    struct tls_task *t = arg;
    t->plug_out = t->plugin_tls_add(t->plug_delta);
    t->dep_out = dep_tls_bump(t->dep_delta);
    return 0;
}

static int loaded_from(const void *address, const char *path, const char *scene)
{
    Dl_info info;
    if (!address || !dladdr(address, &info) || !info.dli_fname || strcmp(info.dli_fname, path))
        return 0;
    printf("%s loaded %s\n", scene, info.dli_fname);
    return 1;
}

int main(int argc, char **argv)
{
    int disk = argc == 2 && !strcmp(argv[1], DISK_LDSO_ARG);
    int system = argc == 2 && !strcmp(argv[1], SYSTEM_LDSO_ARG);
    const char *nopie = system ? SYSTEM_LDSO_EXEC :
                        disk ? DISK_LDSO_DIR "/musl_ldso_nopie" : "/app/musl_ldso_nopie";
    CHECK(argc == 1 || disk || system);
    CHECK(dep_init_seq() == 1);
    CHECK(dep_copy_value == 77);
    CHECK(dep_relro_fn(4) == 13);
    CHECK(dep_compute(5) == 93);
    CHECK(!disk || loaded_from((const void *)dep_compute, DISK_LDSO_DIR "/libdunit_test_dep.so", "[DISK-LDSO]"));
    CHECK(!system || loaded_from((const void *)dep_compute, SYSTEM_LDSO_DEP, "[SYSTEM-LDSO]"));
    CHECK(!system || loaded_from(dlsym(RTLD_DEFAULT, "malloc"), SYSTEM_LDSO_INTERP, "[SYSTEM-LDSO]"));

    unsigned char r1[32] = {0}, r2[32] = {0};
    CHECK(getrandom(r1, sizeof r1, 0) == (ssize_t)sizeof r1);
    CHECK(getentropy(r2, sizeof r2) == 0);
    CHECK(memcmp(r1, r2, sizeof r1) != 0);
    puts(system ? "[SYSTEM-LDSO] dynamic PIE + DT_NEEDED + getrandom PASS" :
         disk ? "[DISK-LDSO] dynamic PIE + DT_NEEDED + getrandom PASS" :
                "[LDSO] dynamic PIE + DT_NEEDED + /system/lib + getrandom PASS");

    void *missing = dlopen("missing_dso_that_does_not_exist.so", RTLD_NOW);
    CHECK(missing == NULL && dlerror() != NULL);

    void *handle = dlopen("libdunit_test_plugin.so", RTLD_NOW);
    CHECK(handle != NULL);

    void (*set_fini)(int *) = (void (*)(int *))dlsym(handle, "plugin_set_fini_flag");
    void (*init_info)(int *, int *) = (void (*)(int *, int *))dlsym(handle, "plugin_init_info");
    int (*plugin_run)(int) = (int (*)(int))dlsym(handle, "plugin_run");
    int (*plugin_tls_add)(int) = (int (*)(int))dlsym(handle, "plugin_tls_add");
    int *(*plugin_dep_addr)(void) = (int *(*)(void))dlsym(handle, "plugin_dep_copy_addr");
    CHECK(set_fini && init_info && plugin_run && plugin_tls_add && plugin_dep_addr);
    CHECK(!disk || loaded_from((const void *)plugin_run, DISK_LDSO_DIR "/libdunit_test_plugin.so", "[DISK-LDSO]"));
    CHECK(!system || loaded_from((const void *)plugin_run, SYSTEM_LDSO_PLUGIN, "[SYSTEM-LDSO]"));

    int dep_seq = 0, plug_seq = 0;
    init_info(&dep_seq, &plug_seq);
    CHECK(dep_seq == 1 && plug_seq == 2);
    CHECK(plugin_run(5) == 1093);
    CHECK(plugin_dep_addr() == dep_copy_addr());

    int fini_flag = 0;
    set_fini(&fini_flag);

    struct tls_task t1 = { plugin_tls_add, 11, 3, 0, 0 };
    struct tls_task t2 = { plugin_tls_add, 22, 7, 0, 0 };
    pthread_t p1, p2;
    CHECK(pthread_create(&p1, NULL, tls_worker, &t1) == 0);
    CHECK(pthread_create(&p2, NULL, tls_worker, &t2) == 0);
    CHECK(pthread_join(p1, NULL) == 0);
    CHECK(pthread_join(p2, NULL) == 0);
    CHECK(t1.plug_out == 111 && t1.dep_out == 13);
    CHECK(t2.plug_out == 122 && t2.dep_out == 17);
    CHECK(plugin_tls_add(1) == 101);
    CHECK(dep_tls_bump(1) == 11);
    puts("[LDSO] multi-thread dynamic TLS (DTV) PASS");

    CHECK(dlclose(handle) == 0);
    puts("[LDSO] dlopen + dlsym + transitive DT_NEEDED + dlclose PASS");

    pid_t pid = 0;
    int status = 0;
    char *copy_argv[] = { "musl_ldso_nopie", NULL };
    CHECK(posix_spawn(&pid, nopie, NULL, NULL, copy_argv, environ) == 0);
    CHECK(waitpid(pid, &status, 0) == pid && WIFEXITED(status) && WEXITSTATUS(status) == 0);

    char *fini_argv[] = { "musl_ldso_nopie", "fini-order", NULL };
    CHECK(posix_spawn(&pid, nopie, NULL, NULL, fini_argv, environ) == 0);
    CHECK(waitpid(pid, &status, 0) == pid && WIFEXITED(status) && WEXITSTATUS(status) == 0);

    char *relro_argv[] = { "musl_ldso_nopie", "relro-fault", NULL };
    char *system_relro_argv[] = { "musl_ldso_nopie", "relro-fault", SYSTEM_LDSO_ARG, NULL };
    CHECK(posix_spawn(&pid, nopie, NULL, NULL, system ? system_relro_argv : relro_argv, environ) == 0);
    if (system)
        printf("[SYSTEM-LDSO] expected RELRO fault child pid=%ld\n", (long)pid);
    CHECK(waitpid(pid, &status, 0) == pid && WIFSIGNALED(status));
    CHECK(!system || WTERMSIG(status) == SIGSEGV);
    puts("[LDSO] PT_GNU_RELRO read-only enforcement PASS");

    puts("[LDSO] all checks PASS");
    return 0;
}
