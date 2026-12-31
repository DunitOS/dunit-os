#include <dlfcn.h>
#include <stddef.h>
#include <stdio.h>
#include <unistd.h>
#include <string.h>
#define MIB (1024u * 1024u)
int main(void) {
    void *handle = dlopen("/system/lib/libdunit_large_probe.so", RTLD_NOW | RTLD_LOCAL);
    if (!handle) { fprintf(stderr, "LARGE_DSO_FAIL open: %s\n", dlerror()); return 1; }
    unsigned (*at)(size_t) = (unsigned (*)(size_t))dlsym(handle, "large_dso_at");
    if (!at || at(0) != 0x31 || at(16u*MIB-1) != 0x42 || at(16u*MIB) != 0x53 ||
        at(20u*MIB-1) != 0x64 || at(20u*MIB) != 256u || at(19u*MIB) != 0) {
        fputs("LARGE_DSO_FAIL contents\n", stderr); dlclose(handle); return 2;
    }
    if (dlclose(handle) != 0) { fputs("LARGE_DSO_FAIL close\n", stderr); return 3; }
    static const char ok[] = "LARGE_DSO_PASS real mapped 20MiB readonly payload and dlclose\n";
    return write(STDOUT_FILENO, ok, sizeof ok-1) == (ssize_t)(sizeof ok-1) ? 0 : 4;
}
