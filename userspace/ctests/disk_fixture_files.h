#ifndef DUNIT_DISK_FIXTURE_FILES_H
#define DUNIT_DISK_FIXTURE_FILES_H

#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>

#define FIXTURE_FNV_OFFSET UINT64_C(14695981039346656037)
#define FIXTURE_FNV_PRIME UINT64_C(1099511628211)

struct disk_fingerprint {
    size_t bytes;
    uint64_t hash;
};

/* Volatile reads prevent the compiler from replacing a loaded ELF payload
 * with the hash of its static initializer. */
static inline uint64_t disk_hash(uint64_t hash, const volatile unsigned char *data, size_t len)
{
    for (size_t i = 0; i < len; ++i)
        hash = (hash ^ data[i]) * FIXTURE_FNV_PRIME;
    return hash;
}

static inline int disk_fixture_file(const char *source, const char *target, int seed,
                                    struct disk_fingerprint *result)
{
    FILE *src = fopen(source, "rb");
    if (!src) {
        perror(source);
        return 0;
    }
    FILE *dst = fopen(target, seed ? "wb" : "rb");
    if (!dst) {
        perror(target);
        fclose(src);
        return 0;
    }

    unsigned char expected[16384], actual[16384];
    size_t len;
    int ok = 1;
    *result = (struct disk_fingerprint){0, FIXTURE_FNV_OFFSET};
    while ((len = fread(expected, 1, sizeof expected, src)) != 0) {
        if (seed)
            ok = fwrite(expected, 1, len, dst) == len;
        else
            ok = fread(actual, 1, len, dst) == len && !memcmp(expected, actual, len);
        if (!ok)
            break;
        result->bytes += len;
        result->hash = disk_hash(result->hash, expected, len);
    }

    ok = ok && result->bytes != 0 && !ferror(src);
    if (ok && seed)
        ok = fflush(dst) == 0 && fsync(fileno(dst)) == 0;
    else if (ok)
        ok = fgetc(dst) == EOF && !ferror(dst);
    if (fclose(dst) != 0)
        ok = 0;
    if (fclose(src) != 0)
        ok = 0;
    return ok;
}

#endif
