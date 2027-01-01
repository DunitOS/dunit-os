# Dedicated volatile PBC Live test

This is a non-installing offline recovery image, not the stock Minimal or DWM
release and not the installed protected profile. It boots with
`dunit.root=recovery` and contains no installer ESP or BIOS installer payload.
It neither auto-mounts disk storage nor writes any package under `/persist`
or `/system`. The current catalog contains only the exact independently
reviewed, previously native-built bzip2 1.0.8 binary package. Source builds
are the default for PBC and are explicitly unavailable in this test edition;
there is no silent fallback to a binary.

Build the current native userspace including PBC and the current kernel
using the normal source build. With the actual independently reviewed native
stage and exact manifest:

```sh
python3 tools/pack_pbc_live_test.py --stock build/initrd.img \
  --stage /path/to/verified/stage --review /path/to/review.json \
  --out build/pbc-live-test.iso
python3 tools/test_pbc_live_test.py --iso build/pbc-live-test.iso
```

The packer verifies the exact historical review SHA256
`efbed50f87a571fcf3f87874c0819d7c0c328f51d861765ddebb02879b699aac`,
all four real artifact sizes/digests, stock Minimal identity and the native
PBC ELF. The historical stage was built from upstream bzip2 1.0.8 source
inside Dunit; this Live edition installs those reviewed bytes, not a fresh
source build. No publisher signature or general binary catalog claim.

In the Live kernel terminal:

```text
exec /app/pbc -i bzip2 --binary
exec /app/pbc run bzip2 -h
echo native-live-roundtrip > /tmp/pbc-input
exec /app/pbc run bzip2 --output /tmp/pbc-compressed -- -1 -c /tmp/pbc-input
exec /app/pbc run bzip2 -t /tmp/pbc-compressed
exec /app/pbc run bzip2 --output /tmp/pbc-roundtrip -- -d -c /tmp/pbc-compressed
cat /tmp/pbc-roundtrip
```

The actual installer verifies the complete reviewed tree before writes,
creates an exclusive fresh volatile candidate under `/tmp/pbc-live-store`,
copies, syncs and rereads all bytes, and never overwrites an earlier stage.
The launcher re-verifies the candidate before launching the ordinary native
child. It permits only help, test, and bounded stream compression/decompression
with regular `/tmp` leaves, clears BZIP/BZIP2 and bounds child lifetime. The
explicit output option redirects only to a fresh ordinary
`/tmp` leaf and uses real process file actions. This is a controlled Live
test, not adversarial execution isolation; MemFS has ambient writable paths.
No global PATH changes, protected persistent grant, OS selection, Internet
or arbitrary source recipe execution is implied. Ordinary bzip2 file-mode
metadata operations (e.g. fchmod/utime) are not qualified; the actual stream
roundtrip is qualified.

The acceptance tool uses a fresh regular disposable 128 MiB NVMe image,
tests source-default refusal, launch-before-install refusal, exact binary
install, actual native help/compress/test/decompress and matching output,
duplicate install refusal, and a cold boot proving the volatile package
disappeared. The entire attached scratch disk digest remains unchanged.
