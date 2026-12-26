/* Normal native random API startup and source-availability witness.
 * Optional Dunit-PB Mbed TLS backend is a separate statically linked dependency.
 * No sample values are logged; returned byte counts are not entropy-quality tests.
 */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/random.h>
#include <unistd.h>
#ifdef DUNIT_MBEDTLS_WITNESS
#include <psa/crypto.h>
#endif

#define CHECK(x) do { if (!(x)) { fprintf(stderr, "[ENTROPY-WITNESS] FAIL line=%d errno=%d\n", __LINE__, errno); return 1; } } while (0)

static int unchanged(const unsigned char *p, size_t n)
{
    while (n--) if (*p++ != 0xa5) return 0;
    return 1;
}

int main(int argc, char **argv)
{
    unsigned char buf[4096];
    const unsigned char supplemental[] = "ordinary-test-device-write";
    CHECK(argc == 2);
    const int ready = strcmp(argv[1], "ready") == 0;
    CHECK(ready || strcmp(argv[1], "unavailable") == 0);
    CHECK(getrandom(NULL, 0, 0) == 0);
    memset(buf, 0xa5, sizeof buf);
    if (ready) {
        CHECK(getrandom(buf, 32, 0) == 32);
        CHECK(getrandom(buf, 32, GRND_NONBLOCK) == 32);
        CHECK(getentropy(buf, 32) == 0);
        /* Ordinary bulk random consumption exceeds the kernel reseed budget. */
        for (size_t i = 0; i < 20; ++i) CHECK(getrandom(buf, sizeof buf, 0) == sizeof buf);
        puts("[ENTROPY-WITNESS] trusted getrandom/getentropy; 81920B beyond initial budget PASS");
    } else {
        errno = 0;
        CHECK(getrandom(buf, 32, 0) == -1 && errno == EAGAIN && unchanged(buf, sizeof buf));
        errno = 0;
        CHECK(getrandom(buf, 32, GRND_NONBLOCK) == -1 && errno == EAGAIN && unchanged(buf, sizeof buf));
        errno = 0;
        CHECK(getentropy(buf, 32) == -1 && errno == EAGAIN && unchanged(buf, sizeof buf));
        puts("[ENTROPY-WITNESS] unready getrandom/getentropy EAGAIN, unchanged output PASS");
    }
    const char *names[] = {"/dev/random", "/dev/urandom"};
    for (size_t i = 0; i < 2; ++i) for (int nonblock = 0; nonblock <= 1; ++nonblock) {
        int fd = open(names[i], O_RDWR | (nonblock ? O_NONBLOCK : 0));
        CHECK(fd >= 0);
        memset(buf, 0xa5, sizeof buf);
        if (ready) {
            CHECK(read(fd, buf, 32) == 32);
        } else {
            errno = 0;
            CHECK(read(fd, buf, 32) == -1 && errno == EIO && unchanged(buf, sizeof buf));
        }
        CHECK(write(fd, supplemental, sizeof supplemental) == sizeof supplemental);
        memset(buf, 0xa5, sizeof buf);
        if (ready) {
            CHECK(read(fd, buf, 32) == 32);
        } else {
            errno = 0;
            CHECK(read(fd, buf, 32) == -1 && errno == EIO && unchanged(buf, sizeof buf));
        }
        CHECK(close(fd) == 0);
    }
    if (ready) puts("[ENTROPY-WITNESS] both random devices normal blocking/nonblocking reads/writes PASS");
    else {
        errno = 0;
        CHECK(getrandom(buf, 32, 0) == -1 && errno == EAGAIN && unchanged(buf, sizeof buf));
        puts("[ENTROPY-WITNESS] both random devices EIO, blocking/nonblocking; supplemental writes do not enable crypto PASS");
    }
#ifdef DUNIT_MBEDTLS_WITNESS
    psa_status_t status = psa_crypto_init();
    if (status == PSA_SUCCESS) status = psa_generate_random(buf, 32);
    printf("[ENTROPY-WITNESS] PSA startup/random status=%ld\n", (long)status);
    if (ready) CHECK(status == PSA_SUCCESS);
    else CHECK(status == PSA_ERROR_INSUFFICIENT_ENTROPY);
    puts(ready ? "[ENTROPY-WITNESS] upstream Mbed TLS trusted PSA RNG PASS" :
         "[ENTROPY-WITNESS] upstream Mbed TLS unavailable PSA RNG failed closed PASS");
#endif
    memset(buf, 0, sizeof buf);
    puts(ready ? "[ENTROPY-WITNESS] READY PASS" : "[ENTROPY-WITNESS] UNAVAILABLE PASS");
    return 0;
}
