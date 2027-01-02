/* Native directory snapshots: real names, exact type, seek, bounds and errors.
 * The kernel wire name has 64 counted bytes; musl appends the NUL itself. */
#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <stddef.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

#define CHECK(test) do { if (!(test)) { \
    printf("[MUSL-DIR] FAIL line=%d errno=%d\n", __LINE__, errno); return 1; \
} } while (0)
#define DIR_PATH "/tmp/musl-dir-probe"
_Static_assert(sizeof(struct dirent) == 280 && _Alignof(struct dirent) == 8 &&
    offsetof(struct dirent, d_name) == 19 && offsetof(struct dirent, d_type) == 18 &&
    offsetof(struct dirent, d_reclen) == 16, "native Rust dirent layout");

static int add_file(const char *path)
{
    int fd = open(path, O_WRONLY | O_CREAT | O_EXCL, 0600);
    return fd < 0 ? -1 : close(fd);
}

static int boundary(void)
{
    char leaf63[64], leaf64[65], utf64[65], long65[66], path[128];
    memset(leaf63, 'x', 63); leaf63[63] = 0;
    memset(leaf64, 'x', 64); leaf64[64] = 0;
    for (int i = 0; i < 32; i++) {
        utf64[2*i] = (char)0xc3; utf64[2*i+1] = (char)0xa9;
    }
    utf64[64] = 0;
    memset(long65, 'z', 65); long65[65] = 0;
    CHECK(mkdir(DIR_PATH, 0700) == 0);
    DIR *d = opendir(DIR_PATH);
    CHECK(d);
    errno = 0;
    CHECK(!readdir(d) && errno == 0);
    CHECK(closedir(d) == 0);
    const char *names[] = {leaf63, leaf64, utf64, "subdir"};
    for (int i = 0; i < 4; i++) {
        CHECK(snprintf(path, sizeof path, "%s/%s", DIR_PATH, names[i]) > 0);
        CHECK(i == 3 ? mkdir(path, 0700) == 0 : add_file(path) == 0);
    }
    d = opendir(DIR_PATH);
    CHECK(d);
    struct dirent *e;
    unsigned seen = 0;
    int count = 0;
    errno = 0;
    while ((e = readdir(d))) {
        int match = -1;
        for (int i = 0; i < 4; i++)
            if (!strcmp(e->d_name, names[i])) match = i;
        CHECK(match >= 0);
        CHECK(!(seen & (1u << match)));
        CHECK(e->d_type == (match == 3 ? DT_DIR : DT_REG));
        seen |= 1u << match;
        count++;
        CHECK(snprintf(path, sizeof path, "%s/%s", DIR_PATH, e->d_name) > 0);
        struct stat st;
        CHECK(stat(path, &st) == 0);
        CHECK(match == 3 ? S_ISDIR(st.st_mode) : S_ISREG(st.st_mode));
    }
    CHECK(errno == 0 && count == 4 && seen == 15);
    errno = 0;
    CHECK(dirfd(d) == -1 && errno == ENOTSUP);
    rewinddir(d);
    struct dirent local, *result;
    unsigned seen_r = 0;
    for (;;) {
        CHECK(readdir_r(d, &local, &result) == 0);
        if (!result) break;
        CHECK(result == &local);
        for (int i = 0; i < 4; i++)
            if (!strcmp(result->d_name, names[i])) seen_r |= 1u << i;
    }
    CHECK(seen_r == 15);
    rewinddir(d);
    CHECK((e = readdir(d)) != NULL);
    long cookie = telldir(d);
    CHECK((e = readdir(d)) != NULL);
    char second[sizeof e->d_name];
    strcpy(second, e->d_name);
    seekdir(d, cookie);
    CHECK((e = readdir(d)) != NULL && !strcmp(second, e->d_name));
    CHECK(closedir(d) == 0);
    CHECK(snprintf(path, sizeof path, "%s/%s", DIR_PATH, leaf64) > 0);
    int fd = open(path, O_RDONLY);
    CHECK(fd >= 0);
    errno = 0;
    CHECK(!fdopendir(fd) && errno == ENOTSUP);
    CHECK(fcntl(fd, F_GETFD) >= 0 && close(fd) == 0);
    puts("[MUSL-DIR] ABI dirent=280 readdir_r=exact fdopendir=ENOTSUP");

    CHECK(snprintf(path, sizeof path, "%s/%s", DIR_PATH, long65) > 0);
    CHECK(add_file(path) == 0); /* creation limit is independent of wire capacity */
    errno = 0;
    d = opendir(DIR_PATH);
    CHECK(!d && errno == EFBIG);
    CHECK(unlink(path) == 0);
    for (int i = 0; i < 4; i++) {
        CHECK(snprintf(path, sizeof path, "%s/%s", DIR_PATH, names[i]) > 0);
        if (!i) {
            errno = 0;
            CHECK(!opendir(path) && errno == ENOTDIR);
        }
        CHECK(i == 3 ? rmdir(path) == 0 : unlink(path) == 0);
    }

    /* A full wire snapshot cannot prove it is complete. Preserve EOVERFLOW
     * rather than silently accepting a truncated 1024-entry listing. */
    for (int i = 0; i < 1023; i++) {
        snprintf(path, sizeof path, "%s/item-%04d", DIR_PATH, i);
        CHECK(add_file(path) == 0);
    }
    d = opendir(DIR_PATH);
    CHECK(d);
    count = 0; errno = 0;
    while (readdir(d)) count++;
    CHECK(errno == 0 && count == 1023);
    CHECK(closedir(d) == 0);
    snprintf(path, sizeof path, "%s/item-%04d", DIR_PATH, 1023);
    CHECK(add_file(path) == 0);
    errno = 0;
    CHECK(!opendir(DIR_PATH) && errno == EOVERFLOW);
    for (int i = 0; i < 1024; i++) {
        snprintf(path, sizeof path, "%s/item-%04d", DIR_PATH, i);
        CHECK(unlink(path) == 0);
    }
    CHECK(rmdir(DIR_PATH) == 0);
    errno = 0;
    CHECK(!opendir(DIR_PATH) && errno == ENOENT);
    puts("[MUSL-DIR] EXACT names=63+64+utf8-64 overlong=EFBIG capacity=1023/1024 seek=ok");
    return 0;
}

int main(void)
{
    DIR *d = opendir("/app");
    CHECK(d);
    int count = 0, found = 0;
    struct dirent *e;
    errno = 0;
    while ((e = readdir(d)) != NULL) {
        count++;
        if (strcmp(e->d_name, "musl_dir") == 0) found = 1;
    }
    CHECK(errno == 0);
    CHECK(closedir(d) == 0);
    printf("[MUSL-DIR] /app entries=%d found_self=%d\n", count, found);
    CHECK(count > 5 && found);
    CHECK(boundary() == 0);
    puts("[MUSL-DIR] OK");
    return 0;
}
