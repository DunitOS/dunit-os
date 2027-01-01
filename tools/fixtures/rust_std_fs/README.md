# Experimental public Rust std filesystem on Dunit (stage 7)

This extends the separate [stage-6 restricted_std witness](../rust_std_public/README.md)
without changing its proof or the production `no_std + alloc` SDK.
A pinned host Rust nightly cross-compiles to the explicit custom Dunit
target; no Linux or generic Unix target identity is selected.

The explicit Dunit filesystem adapter uses the existing native musl
descriptor ABI. It owns and closes a descriptor, validates open flags,
uses actual native read/write and seek, and duplicates descriptors with
the atomic CLOEXEC command. It validates the 144-byte native stat layout
and exposes actual type and size. Paths are bounded UTF-8 at most 256
bytes; NUL and invalid input are rejected. Absolute paths are recognized
only for the Dunit path selector, without selecting Unix filesystem APIs.
The adapter guards the kernel's 64 KiB bounded transfer; this pinned
musl actually returns page-sized 4096-byte short transfers, and ordinary
Rust `write_all` and `fs::read` complete the rest. The initial C witness
incorrectly expected EINVAL for an oversized *musl* write; actual errno=0
and [the Dunit musl transfer helper](https://github.com/DunitOS/dunit-musl/blob/7492af8fcdc070c546769403091930f7b55add76/src/internal/dunit_io.h) explain the short transfer. The corrected
independent C witness verifies the exact 4096 count, not the raw kernel
condition. Its stat fields, prototype assertions, flags, shared cursor,
truncate zero-extension, append and unlink-while-open are real native
behavior, not a Linux emulation.

The public Rust witness covers ordinary `std::fs::File`, `OpenOptions`,
a UTF-8 path, 100001-byte write/read, true short transfers, metadata
type/length, clone shared cursor, truncate/zero-extension, append after
seek, invalid options and bounds, unlink-while-open, and fresh directory
creation/removal. Existing Rust allocator, threads and synchronization
witnesses are rebuilt against the stage-7 sysroot and rerun.

## Reproduce

Generate the six exact preceding overlays using the stage-6 README, then:

```sh
F="$PWD/tools/fixtures"
# T is the pinned host toolchain root, S its rust-src directory, O a new scratch dir.
python3 "$F/rust_std_fs/make-upstream-overlay.py" --rust-src "$S" --output "$O/7"
python3 "$F/rust_std_fs/prepare-private-sysroot.py" --rust-toolchain "$T" \
  --overlay "$O/1" --overlay "$O/2" --overlay "$O/3" --overlay "$O/4" --overlay "$O/5" --overlay "$O/6" \
  --stage7-overlay "$O/7" --output "$O/private"
export RUSTC="$O/private/rustc-wrapper.sh"
export CARGO_TARGET_DIR="$O/target"
export DUNIT_LINK_LOG="$O/link-logs"
# Use the exact same SDK/LLD/builtins/libunwind and offline CARGO_HOME as stage 6.
"$T/bin/cargo" -Zbuild-std=std,panic_abort -Zbuild-std-features=compiler-builtins-mem \
  -Zjson-target-spec build --release --bins --offline --locked \
  --target "$O/private/x86_64-unknown-dunit.json" --manifest-path "$F/rust_std_fs/Cargo.toml"
# Independent C ABI driver with the exact native SDK:
OUTPUT="$O/c" "$F/rust_std_fs/build-native-c.sh"
```

Add the two static ELFs to a test-only Minimal initrd at
`/app/rust_std_fs` and `/app/native-fs-witness`, boot with the existing
`tools/qemu_test.py` in TCG with two CPUs, trusted guest entropy,
and `fs-markers.json` in BIOS and UEFI. The stage-6 source probes can be
rebuilt with the same private sysroot and tested using
`stage6-regression-markers.json`. No physical disk is needed.

## Unsupported boundaries

This remains restricted, experimental std, not native rustc/Cargo or
general filesystem conformance. The kernel does not expose real
permission/timestamp/identity metadata. The compatibility musl mode is
not an authorization fact; mutable permission/time operations,
filesystem locking, directory enumeration, symlinks/hardlinks, canonicalize
and copy are unsupported. The infallible upstream `readonly()` query
on an unknown permission value explicitly diagnoses unavailable metadata
rather than inventing a Boolean; do not use it as an authorization check.
The current rename replacement/atomic-no-replace contract is unqualified,
so both rename operations return Unsupported. NOFOLLOW is explicitly
rejected rather than silently ignored. Successful sync applies to the
actual volatile backend, not a persistent disk durability claim.
