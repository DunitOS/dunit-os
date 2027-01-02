# Experimental public Rust std process spawning on Dunit (stage 9)

This extends the [stage-8 environment witness](../rust_std_env/README.md)
without changing the historical proofs or production SDK. It uses the actual
pinned native Dunit musl posix_spawn, file actions and waitpid interfaces. No
Linux or generic Unix target identity, fork/vfork/exec or new syscall exists.

The first supported subset of Command uses an explicit absolute native ELF
path, inherited stdin/stdout/stderr, real live environment snapshots with
overrides/removals/clear, and optional child-only current directory. The
existing ABI restricts argv (including argv[0]) and environment to 16 entries
each, with at most 128 UTF-8 bytes per entry excluding NUL; the complete
key=value environment string counts. The native chdir action accepts at most
255 path bytes. Reject malformed or oversize requests before spawning; an
explicit empty environment passes a non-null empty pointer array to musl.
Bare or relative program paths are unsupported because the existing
posix_spawnp resolves PATH from the parent environment, rather than the
child's explicitly supplied environment.

The adapter owns the C file action object while avoiding reads of the
initializer's uninitialized padding. Positive PID, waitpid success, nohang
and real status are checked; a reaped child's status is cached without
reusing a stale PID. The independent C fixture verifies the native struct
layout, ABI signatures, isolated cwd and environment, waiting, empty envp,
six refusal cases and ECHILD following each failed spawn. The Rust fixture
checks actual child exits, child-only relative file creation, preserved parent
cwd/env, cached wait, inherited/overridden/removed/empty environment, exact
16-entry/128-byte bounds and rejection of unsupported or oversized requests.

## Reproduce

Generate the preceding eight overlays according to the stage-6 through
stage-8 READMEs and use the same pinned host compiler and native SDK inputs.

```sh
F="$PWD/tools/fixtures"
# T is the pinned host toolchain, S its rust-src, O a new scratch directory.
python3 "$F/rust_std_command/make-upstream-overlay.py" --rust-src "$S" --output "$O/9"
python3 "$F/rust_std_command/prepare-private-sysroot.py" --rust-toolchain "$T" \
  --overlay "$O/1" --overlay "$O/2" --overlay "$O/3" --overlay "$O/4" \
  --overlay "$O/5" --overlay "$O/6" --stage7-overlay "$O/7" \
  --stage8-overlay "$O/8" --stage9-overlay "$O/9" --output "$O/private"
export RUSTC="$O/private/rustc-wrapper.sh"
export CARGO_TARGET_DIR="$O/target" DUNIT_LINK_LOG="$O/link-logs"
# Exact DUNIT_SYSROOT, DUNIT_LLVM_BIN, DUNIT_BUILTINS, DUNIT_LIBUNWIND and offline CARGO_HOME as stage 6.
for manifest in rust_std_command rust_std_env rust_std_fs rust_std_public; do
  "$T/bin/cargo" -Zbuild-std=std,panic_abort -Zbuild-std-features=compiler-builtins-mem \
    -Zjson-target-spec build --release --bins --offline --locked \
    --target "$O/private/x86_64-unknown-dunit.json" --manifest-path "$F/$manifest/Cargo.toml"
done
OUTPUT="$O/c" "$F/rust_std_command/build-native-c.sh"
```

With the independent stage-7 and stage-8 C witnesses, place the three C and
six Rust executables in a test-only Minimal initrd at their names under /app.
Use normal tools/qemu_test.py BIOS and UEFI TCG harness, two CPUs,
trusted guest entropy and command-and-regression-markers.json. This includes
all prior stage-6/7/8 runtime markers, plus real child exits 37/0 for C and
37/0/0/0 for Rust; parent exits 0 and 49 respectively.

## Scope

This remains restricted, experimental std, not native rustc/Cargo,
full process conformance or a production SDK. Explicit stdio redirection,
capture/output, pipes, active-child kill, signal/stopped status behavior,
PATH resolution, fork/exec, and broader filesystem/network/process support
are not qualified. The wait status ABI is the pinned musl's eight-bit
normal exit representation, not a promise of full kernel i32 status.
No new ABI, disk or privilege contract changes.
