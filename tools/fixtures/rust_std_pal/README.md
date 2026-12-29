# Dunit native Rust std PAL, stage 1: allocator and raw I/O

Pinned upstream Rust nightly 2026-12-26 (rustc
`6f5af70d544a37fcfaffeca6e18b7dd13ba9deaf`, Cargo
`09f5d233d6a3eca7f7eeae6b6d637bf81bc3c00d`, LLVM 23.1.8). The native custom
x86-64 target identifies as `target_os=dunit`, `target_env=musl`, not Linux
or Unix. This does not install a compiler or Cargo into Dunit.

## Source and build

`upstream/` contains candidate upstream std source files, not a fork of
Linux PAL. `make-upstream-overlay.py` verifies four exact pinned upstream
source hashes, makes the Dunit-specific selector branches and produces
an eight-file overlay in a new directory without mutating installed sources:

```sh
python3 tools/fixtures/rust_std_pal/make-upstream-overlay.py \
  --rust-src /absolute/pinned/rust-src \
  --output /absolute/new-overlay
```

This selects actual allocator, raw descriptor I/O, errno and error text;
other std selectors remain unimplemented, including the platform startup,
thread synchronization/TLS, time, entropy, filesystem and process APIs.
Do not use this overlay as a complete toolchain or ship unqualified std.

Build the minimal qualification witness with real upstream core/alloc:

```sh
DUNIT_RUST_TOOLCHAIN=/absolute/rustup/toolchains/nightly-2026-12-26-x86_64-unknown-linux-gnu \
DUNIT_MUSL_SYSROOT=/absolute/dunit-musl-sdk \
DUNIT_PAL_OUTPUT=/absolute/new-output-directory \
tools/fixtures/rust_std_pal/build-witness.sh
```

The fixture includes the **same allocator and raw ABI source files** used
by the overlay, rather than a second hand-written implementation. It uses
real Rust `Vec` and direct target `posix_memalign`/`free`, `read`/`write`,
`__errno_location`, and `strerror_r`, with a C CRT from the exact Dunit
musl SDK. All errno mappings listed in the candidate `std::io` wrapper
are checked with C compile-time assertions against the actual target
headers. The raw read/write preserve partial transfers and return actual
errno failures, and the stdio frontend deliberately does not convert
EBADF to successful reads or writes.

`overlay/app/rust_std_pal` is the native test binary. Add it to the stock
archive, boot the ordinary terminal, use `tools/rust_std_pal_markers.json`.
The current native witness linked existing actual pinned core/alloc and
compiler_builtins rlib/rmeta artifacts from stage 0 via rustc, with `-C
opt-level=3 -C panic=abort`; the provided build script instead supports a
clean fully offline rebuild via Cargo from the pinned rust-src and vendor.

## Narrow verified result (2026-12-29)

- Native QEMU BIOS/TCG PASS on source-built x86-64 Dunit kernel from
  d5b2f9cc5ac157a24132929414e6e201c3fa940e; compatibility-only boot entropy.
- 4096-byte aligned zeroed allocation, growth/shrink retaining payload and
  alignment, invalid Layout refusal with old allocation retained, real Vec
  growth; exact UTF-8 bytes through native pipe; read and write EBADF on
  closed descriptor; real strerror error text and short-buffer refusal.
- Real native pthread created, exited and joined. Rust errno set/get in
  the native worker and main process were independent, checked through C
  errno and Rust accessor. Native process exit 0, VFS handles clean;
  all required markers and zero forbidden markers.
- Candidate `std::io` trait/error-kind wrappers compile-checked (host rustc
  syntax/type check against pinned upstream std API, **not guest execution**).
  The actual native executable exercises raw PAL modules only; no full
  upstream std artifact exists yet. The overlay generator itself was run
  successfully against the pinned installed sources.

| Qualification input/output | SHA-256 |
| --- | --- |
| Dunit musl libc (cd16d84424a4ee360659853b979c895868b6ecfe) | `4c018503f82c25b84898206260c2347ff4b5e54f61a284d550953e2e30b3a138` |
| Source-built Dunit kernel | `74bb69c9736f2eaee754a7a30f4fd22b1288bf39c20af470717110bedfeea87d` |
| Rust staticlib | `3031e112de646f74b9ff5753a9068629279d91f7784eca16ccb7a5c21c0e0e9a` |
| Native 62,592-byte static ELF (four LOADs, 310 symbols) | `a25431073bc66ce8145753bad0cc93652c4f40a9c3b9a6922dd4ddc87619c4fa` |
| Native fixture ISO | `0887ed27db99d9c01726e0ac0c2ccc8d0e669c14361b5f2c3abbb65b28818dfa` |

## Next

Implement real platform init/argv/environment; actual pthread-backed std
synchronization and destructor handling; `Instant`/`SystemTime`; entropy
only via authenticated native entropy contract; then filesystem and child
process interfaces with admitted workspaces and concrete status/pipe semantics.
Only after the complete std PAL links and native Rust `main`, `println!`,
`std::thread`, clocks, file operations and child execution pass should a native
compiler/Cargo bootstrap be attempted. Do not select `unsupported` success
stubs or fake a Linux OS identity to make std compile. Native Cargo remains
offline-first, with strict transport and authorization work kept separate.
