# Dunit Rust std PAL stage 3: CRT startup, arguments and environment

The native x86-64 Dunit Rust target remains `target_os=dunit`,
`target_env=musl`, not Unix or Linux. Pinned upstream rustc nightly
2026-12-26 `6f5af70d544a37fcfaffeca6e18b7dd13ba9deaf`; depends on
stage-1 real Dunit musl allocator and stage-2 time overlay.

## Explicit current contract

The kernel's current native SpawnArgs entry accepts at most 16 argument
slots, 16 environment slots and 128 bytes per item. It converts each
item using UTF-8 validation: invalid UTF-8 is EINVAL, oversized count
or item is E2BIG. Do not silently drop bytes or change kernel permissions
for the Rust port. The startup PAL copies exact readable musl CRT C strings,
validates count, terminator and bounds, publishes an immutable snapshot
once using acquire/release atomics and retains it for process lifetime.
Its low-level representation is byte preserving; it does not invent a
Unix identity or claim arbitrary pointer validity. The unsafe capture
API requires actual readable CRT-owned pointer arrays/strings (or a fully
backed trusted local fixture).

The initial environment snapshot is distinct from live libc `getenv`.
The latter copies actual raw bytes and has an explicit unsafe caller
contract excluding concurrent environment mutation. No public `std::env`
selector is provided: live iteration/mutation and synchronization remain
unqualified. Do not use the initial snapshot as a fake replacement for
current environment. A normal in-place libc `execve` attempt returned
EPERM in this tested guest; it was not bypassed. Native `posix_spawn`
uses the supported SpawnArgs contract and was separately verified.

## Source and build

Generate stage 1 and stage 2 overlays first. Then:

```sh
python3 tools/fixtures/rust_std_startup/make-upstream-overlay.py \
  --rust-src /absolute/pinned/rust-src \
  --stage2-overlay /absolute/stage2-overlay \
  --output /absolute/new-stage3-overlay
```

This produces five hash-pinned overlay files: real Dunit runtime startup
and `std::args` candidate, shared immutable byte snapshot, no full std
or env selector. Apply stage 3 after stage 2 in a separate rust-src tree.
The runtime init hooks must be qualified in a full Rust std build; Unix
SIGPIPE policy, TLS destructors and process APIs are not implemented here.
No runtime-owned resource is opened by this stage (the snapshot intentionally
has process lifetime).

Clean offline build of native witness:

```sh
DUNIT_RUST_TOOLCHAIN=/absolute/rustup/toolchains/nightly-2026-12-26-x86_64-unknown-linux-gnu \
DUNIT_MUSL_SYSROOT=/absolute/dunit-musl-sdk \
DUNIT_STARTUP_OUTPUT=/absolute/new-output-directory \
tools/fixtures/rust_std_startup/build-witness.sh
```

The recorded native build uses actual pinned stage-0 upstream
core/alloc/compiler_builtins archive and metadata pairs with real rustc,
linking against exact Dunit musl/CRT. The same candidate raw startup source
and allocator are compiled into the witness. The script supports a clean
fully offline Cargo build from pinned rust-src and offline vendor sources.
Add `overlay/app/rust_std_startup` to a stock archive and execute using
`tools/rust_std_startup_markers.json`.

## Verified narrow qualification (2026-12-29)

QEMU BIOS/TCG PASS on source-built x86-64 Dunit kernel from
`d5b2f9cc5ac157a24132929414e6e201c3fa940e`, exact rebuilt Dunit musl:

- Native SpawnArgs actual child received expected argc, argv terminator,
  envp stack position and initial libc `environ`; empty args, UTF-8 é and
  雪 bytes, exact 128-byte arg, environment with equals in value, empty and
  malformed env entries. No lossy conversion; C CRT and Rust independently
  check the exact arrays.
- Refused two non-UTF-8 spawn requests (arg and env) with EINVAL and two
  oversized requests (129-byte arg and 17 args) with E2BIG. Failure leaves
  PID output unchanged. Kernel behavior preserved unchanged.
- Rust rejects duplicate initialization, overlong strings or excessive
  counts in fully backed local fixtures. Raw non-UTF-8 capture was tested
  only in a local pointer fixture, **not** through kernel SpawnArgs.
- Native C mutates argv and libc env after startup; Rust snapshot remains
  unchanged while actual live getenv reflects the mutation/removal. A
  process-local C setenv/getenv value containing non-UTF-8 bytes is
  preserved; no concurrent environment mutation exercised.
- Actual child PID3 exit 0 and native waitpid reaps it; parent PID2 exit
  0, VFS handles clean. All required markers present and zero forbidden.
  Ordinary compatibility-only boot entropy; no network exercised.

| Qualification input/output | SHA-256 |
| --- | --- |
| Dunit musl libc (cd16d84424a4ee360659853b979c895868b6ecfe) | `4c018503f82c25b84898206260c2347ff4b5e54f61a284d550953e2e30b3a138` |
| Source-built Dunit kernel | `74bb69c9736f2eaee754a7a30f4fd22b1288bf39c20af470717110bedfeea87d` |
| Rust staticlib | `6d4734900ae769cbe23cf03ada06443f5895ac002f5b0dab920703acba4cf89f` |
| Native 70,832-byte static ELF (four LOADs, 285 symbols) | `354cfb696c5bca95d424d8b7c1d12baa7aada7837bc88565332ceed9b3d07aae` |
| Native fixture ISO | `8ca34cc315c7adf807e971412f0fcb7a4ac1cbcb731cc85bc1e8e3856a457f4a` |

Overlay generation tested against exact original args and stage-2 PAL
selectors. Actual raw startup candidate is native-qualified, while public
`std::args`, `std::env`, full upstream `std`, native rustc and Cargo remain
unqualified. Next platform stages: actual thread/TLS/synchronization,
then live std::env operations, verified entropy, file and process APIs.
