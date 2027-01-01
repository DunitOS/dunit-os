# Closed native source-first zlib 1.4 Live fixture

This is a distinct, opt-in volatile C-only PBC profile. The exact upstream
[zlib 1.4 commit](https://github.com/madler/zlib/tree/99623ef7097352da7993ba614161fd6a311e046e)
matches the Dunit-PB recipe. A host-acquired archive is verified against the
reviewed upstream Git blob inventory. Only 29 source files enter the test
initrd, including the unmodified upstream example; configure and Makefile
are inspection inputs, never executed. No zlib object or library is injected.

The existing PBC command `pbc -i zlib` checks the dedicated profile, exact
source tree, 560-entry compact C SDK, builder and real native Clang, LLD and
LLVM ar. The fixed ordinary builder creates fresh volatile work, configures
the two reviewed zconf.h conditionals and six pkg-config substitutions,
compiles 15 actual static native objects, checks their ELF types, archives
them in exact upstream order, links and runs unmodified upstream
`test/example.c` with its gzip output in fresh /tmp. It stages five declared
library files only after successful native execution. PBC verifies every
reviewed artifact before making the exclusive volatile store and reads the
copied stage back. A library-only package declares no executable; `run zlib`
and a binary fallback are rejected. No protected storage or network grant.

## Reproduce

From the repository root, use the exact restored LLVM/SDK/native tools and
pinned source archive:

```sh
F="$PWD/tools/fixtures/pbc_source_zlib"
# SOURCE_ARCHIVE: exact GitHub archive for the pinned commit (plan.json).
# DUNIT_LLVM_BIN, DUNIT_SYSROOT, DUNIT_BUILTINS: pinned host/target inputs.
python3 "$F/prepare-source.py" --archive "$SOURCE_ARCHIVE" --output "$OUT/source"
SOURCE="$OUT/source" OUTPUT="$OUT/host" "$F/build-host-inputs.sh"
# PBC_ELF: current exact native PBC built with the normal Rust userspace flags.
# RESTORE: directory containing the exact native compiler and SDK payloads.
python3 "$F/pack-test.py" --stock "$STOCK_INITRD" --source "$OUT/source" \
  --restore "$RESTORE" --sdk-inventory "$COMPACT_C_SDK_INVENTORY" \
  --builder "$OUT/host/zlib-build-guest" --pbc "$PBC_ELF" \
  --kernel "$KERNEL_ELF" --out "$OUT/zlib-test.iso"
python3 tools/qemu_test.py --iso "$OUT/zlib-test.iso" --image-profile minimal \
  --cpus 2 --mem 1024M --qemu-arg=-cpu --qemu-arg=qemu64 --accel tcg \
  --qmp-transport stdio --timeout 720 --boot-timeout 120 --cmd-timeout 480 \
  --markers-file "$F/markers.json" --workdir "$OUT/bios" --json
# Repeat with --uefi in a fresh workdir. Use the same packer with
# --tamper-source and a fresh ISO, then tampered-markers.json for rejection.
```

The volatile-store contract also has a cold-reset check. Use a fresh regular
128 MiB scratch image (never a physical disk), attach it to the same UEFI
test with the native QEMU harness as `nvme`/512-byte logical, 4096-byte
physical sectors, checksum the full image before and after the positive
test, then boot again with `cold-markers.json`. The stage must not survive
the reset and the whole disk hash must remain equal. The existing
`tools/test_pbc_source_live.py` is the independent bzip2 regression.

`host-reference-review.json` retains the independent host Clang output.
The initial all-15-member invocation exceeded the existing 16-argument
native spawn limit: fixed by two deterministic archive updates without
changing that ABI. The next actual native build ran the full upstream
example but PBC rejected the host archive size. That failure is retained,
not counted as a pass. The bounded `audit` diagnostic exported only the
fresh zlib archive and exact five output digests through the test serial
log. Native archive material was independently reviewed with
`review-native-audit.py` and the pinned host output. Every one of the 15
objects matched byte-for-byte after removing only the compiler-identification
.comment section on comparison copies. The native archive itself is
unchanged and separately pinned in `review.json`; the host reference
remains distinct. The other four artifacts matched exactly. The audit
binary can be built with the normal userspace Rust flags against its own
Cargo.toml; `pack-test.py --audit` uses that diagnostic and the old exact PBC
binary, with `audit-markers.json`. This is a separate diagnostic, not a way
to bypass the normal stage verification.

## Limits

The embedded-source test above uses a host-acquired source archive. The
separate sealed network fixture below qualifies actual isolated guest HTTPS.
Neither claims installed zlib activation or dependency resolution, general
untrusted build-script isolation, whole-system updates, public TLS
qualification or physical Wi-Fi.
The existing bzip2 source and network profiles retain their independent pins.

## Sealed isolated HTTPS on-request fixture

The same exact upstream zlib archive is served by an isolated local TLS 1.3
peer. The test-specific root is generated afresh and never shipped. The
new fixed policy is exact bytes, not a generic URL, and uses the existing
scope-2 fetcher and supervisor. No source tree/archive or libz is embedded.
PBC verifies the sealed SDK/tool context before requesting the worker,
then independently verifies the compressed and expanded hashes, the fixed
311-record tar layout and all 29 reviewed members before materializing
only those source files. A separate host test crate exercises the real
parser against the exact upstream archive and malformed structure/member
cases; the bzip2 parser is unchanged.

Reproduce with the exact source archive and the same SDK inputs as above:

```sh
# Exact current native pbc, pbc_fetcher, init and pbc_live_network_witness
# (build using the regular native userspace Rust flags) in BINARIES.
DUNIT_ZLIB_ARCHIVE="$SOURCE_ARCHIVE" cargo test --offline --locked \
  --manifest-path "$F/net-audit/Cargo.toml"
OUTPUT="$OUT/sealed" "$F/build-sealed-builder.sh"
PYTHONPATH="$PWD/tools" python3 -c 'from pathlib import Path; import sys; from pbc_network_fixture import generate_zlib_source; generate_zlib_source(Path(sys.argv[1]),Path(sys.argv[2]))' \
  "$SOURCE_ARCHIVE" "$OUT/fixture"
python3 "$F/test-network-baseline.py" --stock "$STOCK_INITRD" \
  --init "$BINARIES/init" --kernel "$KERNEL_ELF" --workdir "$OUT/control"
for mode in good corrupt no-link sdk-tamper; do
  python3 "$F/pack-network.py" --stock "$STOCK_INITRD" --restore "$RESTORE" \
    --sdk-inventory "$COMPACT_C_SDK_INVENTORY" --builder "$OUT/sealed/zlib-build-guest" \
    --binaries "$BINARIES" --fixture "$OUT/fixture" --kernel "$KERNEL_ELF" \
    --out "$OUT/$mode.iso" --mode "$mode"
  python3 "$F/test-network.py" --iso "$OUT/$mode.iso" --fixture "$OUT/fixture" \
    --workdir "$OUT/$mode" --mode "$mode" --baseline "$OUT/control"
done
```

The optional compact DWM positive uses the same pinned desktop archive
(`pack-network.py --desktop-archive ...`, `test-network.py --desktop`).
The source build and five artifact hashes remain those of the independent
native review. Good and corrupt peer checks require DHCP, DNS, TLS, HTTP
request and acknowledged response. No-link and corruption leave no inbox
or candidate; the changed SDK is refused before a request. Wrong package,
binary fallback and duplicate are fenced. All test disks are disposable
128 MiB regular NVMe images. A first over-strict absolute QMP zero-write
assertion failed despite both guest contracts and unchanged image hashes:
the independent no-PBC UEFI control records the same one 4096-byte logical
request and zero parent writes. The final runs require exact control/case
counter equality in both snapshots and full unchanged image hashes; the
logical boot counter is not reported as zero. See `network-proof.json`.
