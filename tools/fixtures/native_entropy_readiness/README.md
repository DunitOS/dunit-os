# Native entropy readiness fixture

This intentionally tests normal startup and source absence, not entropy quality
or attacks. Compile through the prepared Dunit musl SDK and OS baseline ISA
wrapper. `-DDUNIT_MBEDTLS_WITNESS` is optional, with the exact native Dunit-PB
Mbed TLS 4.1.2 LTS prefix; plain native SDK mode needs no TLS dependency.

```
CC=/path/dunit-native-cc /path/dunit-sysroot/bin/dunit-cc \
  -O2 entropy_readiness.c -o entropy_readiness
```

Optional PSA witness: add `-DDUNIT_MBEDTLS_WITNESS -I$PREFIX/include`, and
link `-L$PREFIX/lib -lmbedtls -lmbedx509 -ltfpsacrypto` after the source.
Install only this private test ELF into an initrd overlay `/app/entropy_readiness`.
The real QEMU terminal harness runs `exec /app/entropy_readiness ready` for a
trusted provider, and `exec /app/entropy_readiness unavailable` in an explicit
no-provider lane. With virtual CPU `qemu64`, a configured
`rng-random,filename=/dev/urandom` plus `virtio-rng-pci` supplies the positive
VirtIO path; `disable-legacy=on` qualifies modern-only. `-cpu max` separately
qualifies actual successful emulated CPU RNG delivery. The no-provider lane
uses qemu64 without a VirtIO-RNG device. Do not treat QEMU as physical entropy
source certification or run this fixture against the user's live systems.

The full marker manifests require the optional PSA witness. Also overlay the
qualified Dunit-PB `mbedtls_selftest` and `mbedtls_native_platform` executables
and their disposable public `/data/mbed-local-ca.pem` and
`/data/mbed-local-leaf.pem` certificates, generated for the current UTC by the
Mbed TLS package witness recipe; never copy private keys into the guest. The
stock `/app/dufetch` command proves ordinary launch on both trusted and
unavailable configurations. The positive fixture's 81,920-byte consumption
requires renewal beyond the initial output budget. Unavailable device reads
return EIO for both blocking/nonblocking opens while GetRandom/getentropy
return EAGAIN. A legitimate one-byte rate-limited provider must remain unready.
