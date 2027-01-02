/* Native realpath: every traversed component is verified, no fabricated
 * lexical result for invalid paths, and native counted path bounds. */
#define _GNU_SOURCE
#include <stdlib.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>
#include <sys/stat.h>
#include <fcntl.h>
#include <limits.h>
#include <errno.h>

#define ROOT "/tmp/musl-realpath"
#define CHECK(x) do { if (!(x)) { printf("[MUSL-REALPATH] FAIL line=%d errno=%d\n",__LINE__,errno); return 1; } } while (0)
_Static_assert(PATH_MAX > 256, "caller storage must hold native path plus NUL");

static int make_file(const char *p)
{
    int fd = open(p,O_CREAT|O_EXCL|O_WRONLY,0600);
    return fd < 0 ? -1 : close(fd);
}

static int expect_fail(const char *p,int expected)
{
    char output[PATH_MAX];
    memset(output,0x5a,sizeof output);
    errno=0;
    if (realpath(p,output) || errno!=expected) return 0;
    for (size_t i=0;i<sizeof output;i++) if (output[i]!=0x5a) return 0;
    return 1;
}

int main(void)
{
    char out[PATH_MAX], cwd[PATH_MAX], input[PATH_MAX];
    CHECK(getcwd(cwd,sizeof cwd));
    CHECK(realpath("////",out)==out && !strcmp(out,"/"));
    CHECK(realpath(".",out)==out && !strcmp(out,cwd));
    CHECK(mkdir(ROOT,0700)==0);
    CHECK(mkdir(ROOT "/dir",0700)==0);
    CHECK(make_file(ROOT "/dir/data")==0);
    CHECK(realpath(ROOT "//dir/./../dir/data",out)==out && !strcmp(out,ROOT "/dir/data"));
    char *owned=realpath(ROOT "/dir/../dir/data",NULL);
    CHECK(owned && !strcmp(owned,ROOT "/dir/data"));
    free(owned);
    CHECK(chdir(ROOT)==0);
    CHECK(realpath("./dir//data",out)==out && !strcmp(out,ROOT "/dir/data"));
    CHECK(realpath("../../../../../",out)==out && !strcmp(out,"/"));
    CHECK(expect_fail("missing/../dir",ENOENT));
    CHECK(expect_fail("dir/data/",ENOTDIR));
    CHECK(expect_fail("dir/data/../dir",ENOTDIR));
    CHECK(expect_fail("",ENOENT));
    CHECK(chdir(cwd)==0);

    /* Build a genuine 256-byte path while keeping each directory leaf small. */
    char nested[8][257];
    strcpy(nested[0],ROOT);
    int depth=0;
    while (256-strlen(nested[depth])>65) {
        size_t used=strlen(nested[depth]);
        CHECK(depth+1<8);
        strcpy(nested[depth+1],nested[depth]);
        nested[depth+1][used++]='/';
        memset(nested[depth+1]+used,'d',48);
        nested[depth+1][used+48]=0;
        depth++;
        CHECK(mkdir(nested[depth],0700)==0);
    }
    strcpy(input,nested[depth]);
    size_t used=strlen(input);
    input[used++]='/';
    memset(input+used,'f',256-used);
    input[256]=0;
    CHECK(make_file(input)==0);
    CHECK(realpath(input,out)==out && strlen(out)==256 && !strcmp(out,input));
    input[256]='x';input[257]=0;
    CHECK(expect_fail(input,ENAMETOOLONG));
    input[256]=0;
    CHECK(unlink(input)==0);
    while(depth>0) CHECK(rmdir(nested[depth--])==0);
    CHECK(unlink(ROOT "/dir/data")==0);
    CHECK(rmdir(ROOT "/dir")==0 && rmdir(ROOT)==0);
    CHECK(expect_fail(ROOT,ENOENT));
    puts("[MUSL-REALPATH] OK actual=components relative=cwd errors=ENOENT/ENOTDIR bound=256/257 cleanup=ok");
    return 0;
}
