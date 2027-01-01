# Experimental public Rust std environment on Dunit (stage 8)

This extends the separate [stage-7 filesystem witness](../rust_std_fs/README.md)
without changing the historical proofs or production SDK. The explicit Dunit
path and environment selectors do not set a generic Unix or Linux identity.

The current working directory comes from the actual native musl getcwd/chdir
ABI. It validates the returned buffer, NUL termination, UTF-8 and absolute
form, shares the existing bounded UTF-8 path validation with stage 7, and
preserves the underlying errno. Relative file operations and path::absolute
use the real working directory. No fake argv[0]-based current_exe is added.

Environment operations read and mutate the live process-local musl environment,
not the immutable startup snapshot. The std RwLock serializes Rust access;
environment enumeration copies owned byte-preserving entries, including
non-Unicode values and equals signs in values. A foreign C caller must obey
the public unsafe std::env mutation contract; this lock does not synchronize
independent foreign libc writes. The witness is single-threaded, intentionally
does not claim safe concurrent mutation, and does not apply the child-spawn
argument/environment caps to process-local variables.

## Reproduce

Generate the preceding seven overlays according to the stage-6 and stage-7
READMEs. Use the same pinned host compiler and native SDK/linker inputs.

```sh
F="$PWD/tools/fixtures"
# T is the pinned host toolchain, S its rust-src, O a new scratch directory.
python3 "$F/rust_std_env/make-upstream-overlay.py" --rust-src "$S" \
  --stage7-overlay "$O/7" --output "$O/8"
python3 "$F/rust_std_env/prepare-private-sysroot.py" --rust-toolchain "$T" \
  --overlay "$O/1" --overlay "$O/2" --overlay "$O/3" --overlay "$O/4" \
  --overlay "$O/5" --overlay "$O/6" --stage7-overlay "$O/7" \
  --stage8-overlay "$O/8" --output "$O/private"
export RUSTC="$O/private/rustc-wrapper.sh"
export CARGO_TARGET_DIR="$O/target" DUNIT_LINK_LOG="$O/link-logs"
# Exact DUNIT_SYSROOT, DUNIT_LLVM_BIN, DUNIT_BUILTINS, DUNIT_LIBUNWIND and offline CARGO_HOME as stage 6.
for manifest in rust_std_env rust_std_fs rust_std_public; do
  "$T/bin/cargo" -Zbuild-std=std,panic_abort -Zbuild-std-features=compiler-builtins-mem \
    -Zjson-target-spec build --release --bins --offline --locked \
    --target "$O/private/x86_64-unknown-dunit.json" --manifest-path "$F/$manifest/Cargo.toml"
done
OUTPUT="$O/c" "$F/rust_std_env/build-native-c.sh"
```

With the independent stage-7 C witness, place the two C and five Rust
executables in a test-only Minimal initrd at their names under /app.
Use the normal tools/qemu_test.py BIOS and UEFI TCG harness, two CPUs,
trusted guest entropy and env-and-regression-markers.json. This includes
all prior stage-6 and stage-7 runtime markers and exits.

## Scope

This is restricted experimental std, not full std, production SDK,
native rustc/Cargo, general process launching or persistent storage support.
current_exe, home/temp directory policy, PATH splitting/joining and process
Command remain unsupported in this stage. No new syscalls or ABI rights exist.
