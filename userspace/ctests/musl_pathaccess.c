/* Native advisory namespace access profile: actual MemFS read/write/search,
 * no ownership or executable-mode metadata, and no authority delegation. */
#include <unistd.h>
#include <fcntl.h>
#include <sys/stat.h>
#include <stdio.h>
#include <errno.h>
#include <string.h>

static int denied(const char *path, int bits, int expected)
{
    errno = 0;
    return access(path, bits) == -1 && errno == expected;
}

int main(void)
{
    const char *path = "/tmp/access-fixture/file";
    const char *dir = "/tmp/access-fixture";
    struct stat s;
    char data[4] = {0};
    int fd = -1;
    int success = 0;
    if (mkdir(dir, 0700) != 0) goto end;
    if (access(dir, R_OK | W_OK | X_OK) != 0) goto clean_dir;
    if (!denied(path, F_OK, ENOENT) || !denied(path, W_OK, ENOENT)) goto clean_dir;
    fd = open(path, O_CREAT | O_EXCL | O_RDWR, 0600);
    if (fd < 0 || write(fd, "abc", 3) != 3 || close(fd) != 0) goto clean_file;
    fd = -1;
    if (access(path, R_OK | W_OK) != 0 ||
        access("/tmp/access-fixture/../access-fixture/file", R_OK) != 0 ||
        !denied(path, X_OK, EOPNOTSUPP) ||
        !denied(path, 8, EINVAL) ||
        access("/app/calc", R_OK) != 0 ||
        !denied("/app/calc", W_OK, EACCES) ||
        !denied("/app", W_OK | X_OK, EACCES)) goto clean_file;
    errno = 0;
    if (faccessat(AT_FDCWD, path, R_OK, AT_EACCESS) != -1 || errno != EOPNOTSUPP) goto clean_file;
    if (stat(path, &s) != 0 || s.st_size != 3) goto clean_file;
    fd = open(path, O_RDONLY);
    if (fd < 0 || read(fd, data, 3) != 3 || memcmp(data, "abc", 3)) goto clean_file;
    if (close(fd) != 0) goto clean_file;
    fd = -1;
    success = 1;
clean_file:
    if (fd >= 0) close(fd);
    if (unlink(path) != 0) success = 0;
clean_dir:
    if (rmdir(dir) != 0) success = 0;
end:
    printf("[PATHACCESS] %s errno=%d\n", success ? "PASS" : "FAIL", errno);
    return success ? 0 : 1;
}
