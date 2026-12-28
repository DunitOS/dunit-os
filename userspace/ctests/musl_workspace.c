#define _GNU_SOURCE
#include <dunit/abi_query.h>
#include <dunit/workspace.h>
#include <unistd.h>
#include <errno.h>
#include <stdint.h>
#include <pthread.h>
#include <spawn.h>
#include <sys/wait.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

extern char **environ;
static const char self[] = "/app/musl_workspace";
static const char dir[] = "native-workspace-fixture";
static const char file[] = "native-workspace-fixture/config";
static long call(unsigned op, const char *path, unsigned long a, unsigned long b, unsigned long c) {
    return syscall(SYS_WORKSPACE_OP, op, path, path ? strlen(path) : 0, a, b, c);
}
static long identity(void) {
    return syscall(SYS_ABI_QUERY, DUNIT_ABI_QUERY_PROCESS_LINEAGE, DUNIT_PROCESS_LINEAGE_VERSION_V1);
}
static long ordinary(void) {
    return syscall(SYS_ABI_QUERY, DUNIT_ABI_QUERY_PROCESS_LAUNCH, DUNIT_PROCESS_LAUNCH_VERSION_V1);
}
static long read_bytes(char *buf, size_t n) {
    return call(DUNIT_WORKSPACE_READ_AT, file, (unsigned long)buf, n, 0);
}
static long write_bytes(const char *buf, size_t n, unsigned long offset) {
    return call(DUNIT_WORKSPACE_WRITE_AT, file, (unsigned long)buf, n, offset);
}
static int deny(unsigned op, const char *path, unsigned long a, unsigned long b, unsigned long c, int expected) {
    errno = 0;
    return call(op, path, a, b, c) == -1 && errno == expected;
}
static int wait_success(pid_t pid) {
    int status;
    return pid > 0 && waitpid(pid, &status, 0) == pid && WIFEXITED(status) && WEXITSTATUS(status) == 0;
}
static int spawn_child(const char *phase, char *id, char *expected) {
    char *args[] = {"musl_workspace", (char *)phase, id, expected, NULL};
    pid_t pid;
    return posix_spawn(&pid, self, NULL, NULL, args, environ) == 0 && wait_success(pid);
}
static int fail(const char *phase) {
    printf("[WORKSPACE-FAIL] %s errno=%d\n", phase, errno);
    return 1;
}
static int exact(const char *expected) {
    char buf[64] = {0};
    size_t n = strlen(expected);
    return n < sizeof buf && read_bytes(buf, sizeof buf) == (long)n && !memcmp(buf, expected, n);
}
static int descriptor_test(const char *expected) {
    char buf[64] = {0};
    int fd = call(DUNIT_WORKSPACE_OPEN, file, 3, 0, 0);
    int independent = call(DUNIT_WORKSPACE_OPEN, file, 1, 0, 0);
    int duplicate = fd >= 0 ? dup(fd) : -1;
    if (fd < 0 || independent < 0 || duplicate < 0 ||
        read(fd, buf, 2) != 2 || memcmp(buf, expected, 2) ||
        read(duplicate, buf, 2) != 2 || memcmp(buf, expected + 2, 2) ||
        read(independent, buf, 2) != 2 || memcmp(buf, expected, 2) ||
        lseek(fd, -1, SEEK_END) != (off_t)strlen(expected) - 1 ||
        write(duplicate, expected + strlen(expected) - 1, 1) != 1 ||
        lseek(duplicate, 0, SEEK_CUR) != (off_t)strlen(expected) ||
        lseek(fd, 0, SEEK_SET) != 0 ||
        call(DUNIT_WORKSPACE_CHANGE_MODE, file, 0400, 0, 0) != 0 ||
        write(fd, "x", 1) != -1 || errno != EACCES ||
        read(fd, buf, 2) != 2 || memcmp(buf, expected, 2) ||
        call(DUNIT_WORKSPACE_CHANGE_MODE, file, 0200, 0, 0) != 0 ||
        read(duplicate, buf, 1) != -1 || errno != EACCES ||
        call(DUNIT_WORKSPACE_CHANGE_MODE, file, 0600, 0, 0) != 0 ||
        write(independent, "x", 1) != -1 || errno != EACCES ||
        close(fd) || lseek(duplicate, 0, SEEK_SET) != 0 ||
        read(duplicate, buf, strlen(expected)) != (ssize_t)strlen(expected) ||
        memcmp(buf, expected, strlen(expected)) || close(duplicate) || close(independent) ||
        !exact(expected)) return 0;
    return 1;
}
static const char newfile[] = "native-workspace-fixture/new";
static int metadata(unsigned char out[32]) {
    return call(DUNIT_WORKSPACE_METADATA, newfile, (unsigned long)out, 32, 1) == 0;
}
static uint64_t field64(const unsigned char *p) {
    uint64_t x;
    memcpy(&x, p, sizeof x);
    return x;
}
static unsigned field16(const unsigned char *p) {
    return (unsigned)p[0] | ((unsigned)p[1] << 8);
}
static int open_transactions(long id) {
    unsigned char before[32], after[32];
    char bytes[8] = {0};
    if (!deny(DUNIT_WORKSPACE_OPEN, newfile, 3|4|32, 0400, 0, EACCES) ||
        !deny(DUNIT_WORKSPACE_ACCESS, newfile, 0, 0, 0, ENOENT)) return 0;
    int first = call(DUNIT_WORKSPACE_OPEN, newfile, 3|4|32, 0600, 0);
    if (first < 0 || write(first, "abc", 3) != 3 || !metadata(before) ||
        field64(before) == 0 || field64(before+8) != (uint64_t)id || field64(before+16) != 3 ||
        field16(before+24) != 0600 || field16(before+26) != 1 ||
        before[28] || before[29] || before[30] || before[31] ||
        !deny(DUNIT_WORKSPACE_OPEN, newfile, 3|4|8|32, 0600, 0, EEXIST) ||
        !metadata(after) || memcmp(before, after, 32)) return 0;
    int a = call(DUNIT_WORKSPACE_OPEN, newfile, 2|16, 0, 0);
    int b = call(DUNIT_WORKSPACE_OPEN, newfile, 2|16, 0, 0);
    if (a < 0 || b < 0 || lseek(a, 0, SEEK_SET) != 0 ||
        write(a, "de", 2) != 2 || write(b, "f", 1) != 1 ||
        lseek(first, 0, SEEK_SET) != 0 || read(first, bytes, 6) != 6 ||
        memcmp(bytes, "abcdef", 6) || close(a) || close(b) ||
        call(DUNIT_WORKSPACE_CHANGE_MODE, newfile, 0400, 0, 0) != 0 ||
        !deny(DUNIT_WORKSPACE_OPEN, newfile, 2|8, 0, 0, EACCES) ||
        !metadata(after) || field64(after+16) != 6 || field16(after+24) != 0400 ||
        lseek(first, 0, SEEK_SET) != 0 || read(first, bytes, 6) != 6 ||
        memcmp(bytes, "abcdef", 6) ||
        call(DUNIT_WORKSPACE_CHANGE_MODE, newfile, 0600, 0, 0) != 0) return 0;
    int trunc = call(DUNIT_WORKSPACE_OPEN, newfile, 2|8, 0, 0);
    if (trunc < 0 || !metadata(after) || field64(after) != field64(before) ||
        field64(after+16) != 0 || field16(after+24) != 0600 ||
        write(trunc, "fresh", 5) != 5 ||
        lseek(trunc, 4L*1024*1024, SEEK_SET) != 4L*1024*1024 ||
        write(trunc, "x", 1) != -1 || errno != ENOSPC ||
        lseek(trunc, 0, SEEK_CUR) != 4L*1024*1024 || close(trunc) ||
        lseek(first, 0, SEEK_SET) != 0 || read(first, bytes, 6) != 5 ||
        memcmp(bytes, "fresh", 5) || close(first) ||
        !metadata(after) || field64(after+16) != 5) return 0;
    return 1;
}
static long move_file(const char *from, const char *to) {
    return call(DUNIT_WORKSPACE_REPLACE_FILE, from, (unsigned long)to, strlen(to), 0);
}
static long publish_file(const char *from, const char *to) {
    return call(DUNIT_WORKSPACE_PUBLISH_FILE, from, (unsigned long)to, strlen(to), 0);
}
static int fd_metadata(int fd, unsigned char out[32]) {
    return syscall(SYS_WORKSPACE_OP, DUNIT_WORKSPACE_METADATA_FD, fd, 0, out, 32, 1) == 0;
}
static int inode_transactions(void) {
    const char *src = "native-workspace-fixture/src";
    const char *dst = "native-workspace-fixture/dst";
    const char *moved = "native-workspace-fixture/moved";
    const char *blocked = "native-workspace-fixture/blocked";
    const char *blocked_child = "native-workspace-fixture/blocked/new";
    unsigned char src_info[32], dst_info[32], info[32];
    char bytes[8] = {0}, block[1024] = {0};
    int a = call(DUNIT_WORKSPACE_OPEN, src, 3|4|32, 0600, 0);
    int b = call(DUNIT_WORKSPACE_OPEN, dst, 3|4|32, 0600, 0);
    if (a < 0 || b < 0 || write(a, "source", 6) != 6 || write(b, "old", 3) != 3 ||
        !fd_metadata(a, src_info) || !fd_metadata(b, dst_info) || field64(src_info) == field64(dst_info) ||
        lseek(a, 2, SEEK_SET) != 2 || lseek(b, 1, SEEK_SET) != 1 ||
        call(DUNIT_WORKSPACE_CREATE_DIRECTORY, blocked, 0500, 0, 0) != 0 ||
        move_file(src, blocked_child) != -1 || errno != EACCES ||
        move_file(src, blocked) != -1 || errno != EISDIR ||
        call(DUNIT_WORKSPACE_METADATA, src, (unsigned long)info, 32, 1) != 0 || memcmp(info, src_info, 32) ||
        call(DUNIT_WORKSPACE_METADATA, dst, (unsigned long)info, 32, 1) != 0 || memcmp(info, dst_info, 32) ||
        publish_file(src, src) != -1 || errno != EEXIST ||
        publish_file(src, dst) != -1 || errno != EEXIST ||
        move_file(src, src) || move_file(src, dst) ||
        !deny(DUNIT_WORKSPACE_ACCESS, src, 0, 0, 0, ENOENT) ||
        call(DUNIT_WORKSPACE_METADATA, dst, (unsigned long)info, 32, 1) != 0 || memcmp(info, src_info, 32) ||
        !fd_metadata(b, info) || memcmp(info, dst_info, 32) ||
        read(a, bytes, 8) != 4 || memcmp(bytes, "urce", 4) ||
        read(b, bytes, 8) != 2 || memcmp(bytes, "ld", 2) ||
        call(DUNIT_WORKSPACE_CHANGE_MODE, dst, 0400, 0, 0) ||
        write(a, "x", 1) != -1 || errno != EACCES ||
        write(b, "!", 1) != 1 ||
        call(DUNIT_WORKSPACE_CHANGE_MODE, dst, 0600, 0, 0) ||
        publish_file(dst, moved) ||
        call(DUNIT_WORKSPACE_UNLINK_FILE, moved, 0, 0, 0) ||
        !deny(DUNIT_WORKSPACE_ACCESS, moved, 0, 0, 0, ENOENT)) return 0;
    int newer = call(DUNIT_WORKSPACE_OPEN, moved, 3|4|32, 0600, 0);
    if (newer < 0 || !fd_metadata(newer, info) || field64(info) == field64(src_info) ||
        lseek(a, 0, SEEK_SET) != 0 || read(a, bytes, 8) != 6 || memcmp(bytes, "source", 6) ||
        lseek(a, 4L*1024*1024-1024, SEEK_SET) != 4L*1024*1024-1024 ||
        write(a, "x", 1) != 1 || write(newer, block, sizeof block) != -1 || errno != ENOSPC ||
        lseek(newer, 0, SEEK_CUR) != 0 || !fd_metadata(newer, info) || field64(info+16) != 0 ||
        close(a) || write(newer, "new", 3) != 3 || close(newer) ||
        lseek(b, 0, SEEK_SET) != 0 || read(b, bytes, 8) != 4 || memcmp(bytes, "old!", 4) ||
        close(b)) return 0;
    return 1;
}
static long change_fd_mode(int fd, unsigned mode) {
    return syscall(SYS_WORKSPACE_OP, DUNIT_WORKSPACE_CHANGE_MODE_FD, fd, 0, mode, 0, 0);
}
static long list_directory(const char *path, unsigned char *out, size_t capacity) {
    return call(DUNIT_WORKSPACE_LIST_DIRECTORY, path, (unsigned long)out, capacity, 1);
}
static int directory_transactions(void) {
    const char *listing = "native-workspace-fixture/list";
    const char *alpha = "native-workspace-fixture/list/alpha";
    const char *sub = "native-workspace-fixture/list/sub";
    char longname[65], longpath[128];
    memset(longname, 'x', 64); longname[64] = 0;
    snprintf(longpath, sizeof longpath, "%s/%s", listing, longname);
    unsigned char records[240], fresh[240], info[32];
    memset(records, 0x7d, sizeof records);
    if (call(DUNIT_WORKSPACE_CREATE_DIRECTORY, listing, 0700, 0, 0) ||
        call(DUNIT_WORKSPACE_CREATE_FILE, alpha, 0600, 0, 0) ||
        call(DUNIT_WORKSPACE_CREATE_DIRECTORY, sub, 0700, 0, 0) ||
        call(DUNIT_WORKSPACE_CREATE_FILE, longpath, 0600, 0, 0) ||
        list_directory(listing, records, 2) != -1 || errno != ENOSPC) return 0;
    for (size_t i=0; i<sizeof records; ++i) if (records[i] != 0x7d) return 0;
    if (list_directory(listing, records, 3) != 3) return 0;
    const char *names[] = {"alpha", "sub", longname};
    const char *paths[] = {alpha, sub, longpath};
    for (int i=0; i<3; ++i) {
        const unsigned char *entry = records + 80*i;
        const size_t n = strlen(names[i]);
        if (call(DUNIT_WORKSPACE_METADATA, paths[i], (unsigned long)info, 32, 1) ||
            field64(info) != field64(entry) || field16(entry+8) != (i==1?2:1) ||
            field16(entry+10) != n || memcmp(entry+16, names[i], n)) return 0;
        for (size_t j=12; j<16; ++j) if (entry[j]) return 0;
        for (size_t j=16+n; j<80; ++j) if (entry[j]) return 0;
    }
    if (!deny(DUNIT_WORKSPACE_REMOVE_DIRECTORY, listing, 0, 0, 0, ENOTEMPTY) ||
        !deny(DUNIT_WORKSPACE_REMOVE_DIRECTORY, alpha, 0, 0, 0, ENOTDIR) ||
        call(DUNIT_WORKSPACE_CHANGE_MODE, listing, 0500, 0, 0) ||
        !deny(DUNIT_WORKSPACE_REMOVE_DIRECTORY, sub, 0, 0, 0, EACCES) ||
        call(DUNIT_WORKSPACE_CHANGE_MODE, listing, 0300, 0, 0) ||
        list_directory(listing, fresh, 3) != -1 || errno != EACCES ||
        call(DUNIT_WORKSPACE_CHANGE_MODE, listing, 0700, 0, 0) ||
        call(DUNIT_WORKSPACE_REMOVE_DIRECTORY, sub, 0, 0, 0) ||
        list_directory(listing, fresh, 3) != 2 || field16(records+80+8) != 2 ||
        field64(fresh+80) != field64(records+160)) return 0;
    int old = call(DUNIT_WORKSPACE_OPEN, alpha, 3, 0, 0);
    if (old < 0 || write(old, "old", 3) != 3 ||
        call(DUNIT_WORKSPACE_UNLINK_FILE, alpha, 0, 0, 0)) return 0;
    int current = call(DUNIT_WORKSPACE_OPEN, alpha, 3|4|32, 0600, 0);
    if (current < 0 || change_fd_mode(old, 0400) ||
        write(old, "!", 1) != -1 || errno != EACCES ||
        !fd_metadata(old, info) || field16(info+24) != 0400 ||
        !fd_metadata(current, info) || field16(info+24) != 0600 ||
        write(current, "new", 3) != 3 ||
        change_fd_mode(old, 0755) != -1 || errno != EOPNOTSUPP ||
        change_fd_mode(old, 0600) || write(old, "!", 1) != 1 ||
        close(old) || close(current) ||
        call(DUNIT_WORKSPACE_UNLINK_FILE, alpha, 0, 0, 0) ||
        call(DUNIT_WORKSPACE_UNLINK_FILE, longpath, 0, 0, 0) ||
        list_directory(listing, fresh, 3) != 0 ||
        call(DUNIT_WORKSPACE_REMOVE_DIRECTORY, listing, 0, 0, 0) ||
        !deny(DUNIT_WORKSPACE_ACCESS, listing, 0, 0, 0, ENOENT)) return 0;
    return 1;
}
static long positioned_read(int fd, void *bytes, size_t count, uint64_t offset) {
    return syscall(SYS_WORKSPACE_OP, DUNIT_WORKSPACE_READ_FD_AT, fd, 0, bytes, count, offset);
}
static int positioned_transactions(void) {
    const char *path = "native-workspace-fixture/pack";
    char bytes[8] = {0};
    int fd = call(DUNIT_WORKSPACE_OPEN, path, 3|4|32, 0600, 0);
    if (fd < 0 || write(fd, "0123456789", 10) != 10 || lseek(fd, 3, SEEK_SET) != 3) return 0;
    int duplicate = dup(fd), onlywrite = call(DUNIT_WORKSPACE_OPEN, path, 2, 0, 0);
    if (duplicate < 0 || onlywrite < 0 ||
        positioned_read(duplicate, bytes, sizeof bytes, 7) != 3 || memcmp(bytes, "789", 3) ||
        lseek(fd, 0, SEEK_CUR) != 3 ||
        positioned_read(fd, bytes, sizeof bytes, 10) != 0 ||
        positioned_read(fd, bytes, sizeof bytes, UINT64_MAX) != -1 || errno != EINVAL ||
        positioned_read(fd, bytes, 65537, 0) != -1 || errno != EINVAL ||
        positioned_read(onlywrite, bytes, sizeof bytes, 0) != -1 || errno != EACCES ||
        close(onlywrite) ||
        call(DUNIT_WORKSPACE_UNLINK_FILE, path, 0, 0, 0)) return 0;
    int newer = call(DUNIT_WORKSPACE_OPEN, path, 3|4|32, 0600, 0);
    if (newer < 0 || write(newer, "new", 3) != 3 ||
        positioned_read(fd, bytes, 4, 0) != 4 || memcmp(bytes, "0123", 4) ||
        change_fd_mode(fd, 0200) ||
        positioned_read(fd, bytes, sizeof bytes, 0) != -1 || errno != EACCES ||
        change_fd_mode(fd, 0600) ||
        positioned_read(fd, NULL, 0, 0) != 0 ||
        read(duplicate, bytes, 4) != 4 || memcmp(bytes, "3456", 4) ||
        lseek(fd, 0, SEEK_CUR) != 7 ||
        close(fd) || close(duplicate) || close(newer)) return 0;
    return 1;
}
struct thread_test {const char *expected; int success;};
static void *thread_reader(void *opaque) {
    struct thread_test *test = opaque;
    test->success = exact(test->expected);
    return NULL;
}
int main(int argc, char **argv) {
    long id = identity();
    if (id <= 0) return fail("lineage");
    if (argc == 1) {
        char id_text[32], expected[32];
        snprintf(id_text, sizeof id_text, "%ld", id);
        snprintf(expected, sizeof expected, "private-%ld", id);
        if (ordinary() != DUNIT_PROCESS_LAUNCH_DENIED ||
            !deny(DUNIT_WORKSPACE_ADMIT, NULL, 0, 0, 0, EACCES)) return fail("privileged admission");
        printf("[WORKSPACE-ROOT] id=%ld privileged-denied\n", id);
        if (!spawn_child("ordinary", id_text, expected)) return fail("ordinary process");
        char buf[32];
        if (!deny(DUNIT_WORKSPACE_READ_AT, file, (unsigned long)buf, sizeof buf, 0, EACCES))
            return fail("privileged same lineage");
        printf("[WORKSPACE-PASS] id=%ld\n", id);
        return 0;
    }
    if (argc != 4 || id != strtol(argv[2], NULL, 10) ||
        ordinary() != DUNIT_PROCESS_LAUNCH_ORDINARY) return fail("ordinary lineage");
    size_t n = strlen(argv[3]);
    if (n < 2 || n >= 32) return fail("expected text");
    if (!strcmp(argv[1], "after-exec")) {
        if (!exact(argv[3]) || !deny(DUNIT_WORKSPACE_ADMIT, NULL, 0, 0, 0, EEXIST))
            return fail("exec-retained workspace");
        printf("[WORKSPACE-EXEC] id=%ld\n", id);
        return 0;
    }
    if (!strcmp(argv[1], "inherited")) {
        if (!exact(argv[3]) || !deny(DUNIT_WORKSPACE_ADMIT, NULL, 0, 0, 0, EEXIST) ||
            !deny(DUNIT_WORKSPACE_WRITE_AT, file, (unsigned long)"Z", 1, 0, EACCES) ||
            call(DUNIT_WORKSPACE_CHANGE_MODE, file, 0200, 0, 0) != 0 ||
            !deny(DUNIT_WORKSPACE_READ_AT, file, (unsigned long)argv[3], 1, 0, EACCES) ||
            write_bytes("!", 1, n - 1) != 1 ||
            call(DUNIT_WORKSPACE_CHANGE_MODE, file, 0600, 0, 0) != 0)
            return fail("inherited data/modes");
        printf("[WORKSPACE-INHERITED] id=%ld\n", id);
        return 0;
    }
    if (strcmp(argv[1], "ordinary")) return fail("phase");
    char buf[64] = {0};
    // Every independent root lineage starts unadmitted and receives no
    // previous workspace data, even at the exact same relative path.
    if (!deny(DUNIT_WORKSPACE_READ_AT, file, (unsigned long)buf, sizeof buf, 0, EACCES) ||
        !deny(DUNIT_WORKSPACE_ADMIT, NULL, 1, 0, 0, EINVAL) ||
        call(DUNIT_WORKSPACE_ADMIT, NULL, 0, 0, 0) != 0 ||
        !deny(DUNIT_WORKSPACE_ACCESS, file, 0, 0, 0, ENOENT))
        return fail("fresh private admission");
    printf("[WORKSPACE-ADMITTED] id=%ld\n", id);
    if (call(DUNIT_WORKSPACE_CREATE_DIRECTORY, dir, 0700, 0, 0) != 0 ||
        call(DUNIT_WORKSPACE_CREATE_FILE, file, 0600, 0, 0) != 0 ||
        write_bytes(argv[3], n, 0) != (long)n || !exact(argv[3]))
        return fail("ordinary private file");
    errno = 0;
    if (access("/tmp/native-workspace-fixture/config", F_OK) != -1 || errno != ENOENT)
        return fail("ambient VFS alias");
    if (call(DUNIT_WORKSPACE_CHANGE_MODE, file, 0400, 0, 0) != 0 ||
        !spawn_child("inherited", argv[2], argv[3]))
        return fail("ordinary inherited");
    argv[3][n - 1] = '!';
    if (!descriptor_test(argv[3])) return fail("ordinary private descriptor");
    printf("[WORKSPACE-FD] id=%ld\n", id);
    if (!open_transactions(id)) return fail("private open transactions");
    printf("[WORKSPACE-OPEN] id=%ld\n", id);
    if (!inode_transactions()) return fail("inode lease transactions");
    printf("[WORKSPACE-LEASE] id=%ld\n", id);
    if (!directory_transactions()) return fail("directory snapshot and fd mode");
    printf("[WORKSPACE-DIRECTORY] id=%ld\n", id);
    if (!positioned_transactions()) return fail("positioned inode reads");
    printf("[WORKSPACE-PREAD] id=%ld\n", id);
    if (!exact(argv[3]) ||
        call(DUNIT_WORKSPACE_CHANGE_MODE, dir, 0600, 0, 0) != 0 ||
        !deny(DUNIT_WORKSPACE_ACCESS, file, 4, 0, 0, EACCES) ||
        call(DUNIT_WORKSPACE_CHANGE_MODE, dir, 0700, 0, 0) != 0 ||
        !deny(DUNIT_WORKSPACE_CHANGE_MODE, "", 0777, 0, 0, EACCES) ||
        !deny(DUNIT_WORKSPACE_CHANGE_MODE, file, 0640, 0, 0, EOPNOTSUPP) ||
        !deny(DUNIT_WORKSPACE_CHANGE_MODE, file, 1UL << 32, 0, 0, EINVAL) ||
        !deny(DUNIT_WORKSPACE_CREATE_FILE, "../outside", 0600, 0, 0, EINVAL) ||
        !deny(DUNIT_WORKSPACE_CREATE_FILE, "/absolute", 0600, 0, 0, EINVAL) ||
        !deny(DUNIT_WORKSPACE_WRITE_AT, file, (unsigned long)"x", 1, 4UL * 1024 * 1024, ENOSPC) ||
        !deny(DUNIT_WORKSPACE_WRITE_AT, file, 0, 1, 0, EFAULT) ||
        !deny(DUNIT_WORKSPACE_READ_AT, file, 0, 1, 0, EFAULT) ||
        !exact(argv[3]))
        return fail("mode traversal and bounds");
    struct thread_test test = {argv[3], 0};
    pthread_t thread;
    if (pthread_create(&thread, NULL, thread_reader, &test) ||
        pthread_join(thread, NULL) || !test.success) return fail("thread workspace");
    printf("[WORKSPACE-THREAD] id=%ld\n", id);
    printf("[WORKSPACE-POLICY] id=%ld\n", id);
    if (fflush(stdout) != 0) return fail("receipt flush");
    char *next[] = {"musl_workspace", "after-exec", argv[2], argv[3], NULL};
    execve(self, next, environ);
    return fail("exec");
}
