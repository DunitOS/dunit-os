#include "fixture.h"
#include <dlfcn.h>
#include <link.h>
#include <spawn.h>
#include <stdio.h>
#include <string.h>
#include <sys/wait.h>

extern char **environ;

namespace {
// The spawn API takes writable argv strings. Keep them in the PIE's data.
char app_path[] = "/app/cpp20_dso_lifecycle";
char child_arg[] = "--child";

int fail(const char *stage)
{
    fprintf(stderr, "[CPP20-DSO-LIFECYCLE] FAIL %s\n", stage);
    return 1;
}

int count_plugin(dl_phdr_info *info, size_t, void *argument)
{
    if (info->dlpi_name && strcmp(info->dlpi_name, plugin_path) == 0)
        ++*static_cast<int *>(argument);
    return 0;
}

int mapped_plugins()
{
    int count = 0;
    dl_iterate_phdr(count_plugin, &count);
    return count;
}

int child()
{
    if (mapped_plugins() != 0)
        return fail("plugin already mapped before dlopen");

    constexpr int inputs[] = {7, 11};
    constexpr int expected[] = {22, 35};
    for (unsigned i = 0; i < 2; ++i) {
        void *handle = dlopen(plugin_path, RTLD_NOW | RTLD_LOCAL);
        if (!handle)
            return fail("dlopen");

        auto exercise = reinterpret_cast<int (*)(int)>(dlsym(handle, entry_symbol));
        dlerror(); // Clear the error state before testing the nonexistent export.
        const bool absent = !dlsym(handle, "dunit_cxx_lifecycle_not_exported") && dlerror();
        const bool used = exercise && absent && exercise(inputs[i]) == expected[i];
        if (dlclose(handle) != 0)
            return fail("dlclose");
        if (!used)
            return fail("plugin lookup, RTTI, unwind or state");
        // No use of the closed handle or its symbol pointer after dlclose.
        // This is the pinned musl implementation's residency, not POSIX unload.
        if (mapped_plugins() != 1 || !emit_event('x'))
            return fail("plugin residency or trace after close");
    }
    return 0; // Run the global C++ destructor during ordinary process exit.
}

bool run_child()
{
    int report[2];
    if (pipe(report) != 0)
        return false;

    posix_spawn_file_actions_t actions;
    int error = posix_spawn_file_actions_init(&actions);
    pid_t pid = 0;
    if (!error) {
        error = posix_spawn_file_actions_addclose(&actions, report[0]);
        if (!error)
            error = posix_spawn_file_actions_adddup2(&actions, report[1], STDOUT_FILENO);
        if (!error && report[1] != STDOUT_FILENO)
            error = posix_spawn_file_actions_addclose(&actions, report[1]);
        char *argv[] = {app_path, child_arg, nullptr};
        if (!error)
            error = posix_spawn(&pid, app_path, &actions, nullptr, argv, environ);
        posix_spawn_file_actions_destroy(&actions);
    }
    close(report[1]);
    if (error) {
        close(report[0]);
        return false;
    }

    constexpr char expected[] = "CrxrxD";
    char trace[sizeof(expected)] = {};
    size_t bytes = 0;
    ssize_t n = 0;
    // One extra byte of capacity distinguishes exact trace + EOF from excess.
    while (bytes < sizeof(trace)) {
        n = read(report[0], trace + bytes, sizeof(trace) - bytes);
        if (n < 0 && errno == EINTR)
            continue;
        if (n <= 0)
            break;
        bytes += static_cast<size_t>(n);
    }
    close(report[0]);

    int status;
    pid_t reaped;
    do {
        reaped = waitpid(pid, &status, 0);
    } while (reaped < 0 && errno == EINTR);
    if (n != 0 || bytes != sizeof(expected) - 1 ||
        memcmp(trace, expected, sizeof(expected) - 1) != 0) {
        fprintf(stderr, "[CPP20-DSO-LIFECYCLE] trace: %.*s (bytes=%zu)\n",
                static_cast<int>(bytes), trace, bytes);
        return false;
    }
    return reaped == pid && WIFEXITED(status) && WEXITSTATUS(status) == 0;
}
}  // namespace

int main(int argc, char **argv)
{
    if (argc == 2 && strcmp(argv[1], child_arg) == 0)
        return child();
    if (argc != 1 || !run_child() || !run_child())
        return fail("two complete child lifecycles");
    puts("[CPP20-DSO-LIFECYCLE] two loads per child: RTTI and unwind passed");
    puts("[CPP20-DSO-LIFECYCLE] two exit traces exactly CrxrxD");
    return 0;
}
