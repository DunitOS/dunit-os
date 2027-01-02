/* Run the exact Dunit algorithm against ordinary host lstat/getcwd for
 * boundary checks not constructible in current Dunit (actual symlink). */
#define _GNU_SOURCE
#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>
char *dunit_realpath(const char *, char *);
int main(void)
{
    char work[]="/tmp/dunit-realpath-host-XXXXXX", out[PATH_MAX], cwd[PATH_MAX];
    assert(getcwd(cwd,sizeof cwd));
    assert(mkdtemp(work));
    assert(chdir(work)==0);
    assert(mkdir("dir",0700)==0);
    int fd=open("dir/file",O_CREAT|O_EXCL|O_WRONLY,0600);
    assert(fd>=0 && close(fd)==0);
    char *owned=dunit_realpath("./dir/../dir/file",NULL);
    assert(owned && strstr(owned,"/dir/file") && !strncmp(owned,work,strlen(work)));
    free(owned);
    assert(symlink("dir","link")==0);
    memset(out,0x5a,sizeof out);
    assert(!dunit_realpath("link/file",out) && errno==ENOTSUP && out[0]==0x5a);
    assert(!dunit_realpath("no/../dir/file",out) && errno==ENOENT);
    assert(!dunit_realpath("dir/file/..",out) && errno==ENOTDIR);
    assert(!dunit_realpath("",out) && errno==ENOENT);
    assert(!dunit_realpath(NULL,out) && errno==EINVAL);
    char over[258];memset(over,'x',257);over[257]=0;
    assert(!dunit_realpath(over,out) && errno==ENAMETOOLONG);
    assert(unlink("link")==0 && unlink("dir/file")==0 && rmdir("dir")==0);
    assert(chdir(cwd)==0 && rmdir(work)==0);
    puts("Dunit realpath host boundary + explicit symlink refusal PASS");
    return 0;
}
