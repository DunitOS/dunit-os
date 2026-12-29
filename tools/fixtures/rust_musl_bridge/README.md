# Native Rust bootstrap, stage 0

The host compiler is pinned upstream Rust nightly 2026-12-26 (rustc
1.103.0-nightly, `6f5af70d544a37fcfaffeca6e18b7dd13ba9deaf`, LLVM
23.1.8; Cargo `09f5d233d6a3eca7f7eeae6b6d637bf81bc3c00d`). The fixture
uses a distinct `target_os=dunit`, `target_env=musl` static ELF target, not
Linux target substitution. It is not a distributable general-purpose target
specification; the witness supplies the Dunit CRT and native ABI through the
existing musl SDK linker wrapper, not through rustc's host linker.

To reproduce, supply the matching rust-src with its upstream vendored
library dependency tree and the Dunit musl SDK sysroot. No network is used:

```sh
DUNIT_RUST_TOOLCHAIN=/absolute/rustup/toolchains/nightly-2026-12-26-x86_64-unknown-linux-gnu \
DUNIT_MUSL_SYSROOT=/absolute/dunit-musl-sdk \
DUNIT_BRIDGE_OUTPUT=/absolute/new-output-directory \
./tools/fixtures/rust_musl_bridge/build-witness.sh
```

This produces a static native binary under `overlay/app/rust_musl_bridge`,
link map, exact ELF/ABI checks and provenance hashes. The native QEMU test
uses `tools/rust_musl_bridge_markers.json`: add the executable to a stock
Dunit boot archive at `/app/rust_musl_bridge` and execute from the normal
terminal, under an ordinary (untrusted) process context. Require the exact
pipe payload, exit 0, and clean process handles. Rust `core` and `alloc` are
built from actual upstream source; the witness uses a genuine Rust heap
container, sorting, formatting, 64-byte aligned allocation, and libc pipe
I/O. A panic or allocation failure exits nonzero, not a fake success.

## Next stages (not implemented by this witness)

1. Real Dunit Rust `std` PAL and `libc` Rust target bindings from the exact
   Dunit musl headers. Implement CRT startup, argc/argv/environment,
   allocator, errno, stdio, clock/entropy, real thread/TLS and associated
   synchronization. Do not select the Linux PAL or assume Linux raw syscall
   numbering. Unsupported `std` APIs must return a real error; specifically,
   upstream unsupported stdio discards bytes and reports success, and
   unsupported single-thread synchronization is not acceptable here.
2. Implement and qualify `std::fs` and `std::process` using Dunit's actual
   admitted-workspace, file metadata, spawn, wait, pipe and access contracts.
   Do not fabricate UID/GID, mode bits, or claim persistent arbitrary POSIX
   directories. No general unsafe identity inheritance.
3. Cross-build the actual upstream compiler sources for the Dunit host.
   The Linux host rustc comes with LLVM 23.1.8; the prior Dunit LLVM C++
   toolchain is 23.1.5. Match Rust's pinned LLVM requirements and upstream
   patches rather than assume ABI compatibility; qualify native LLVM and
   runtime first. A native `rustc --version` is necessary but insufficient:
   invoke rustc inside Dunit to compile/link and run a Rust test inside Dunit.
4. Bootstrap upstream Cargo against that exact native compiler and std.
   First qualify offline dependency-free build, local dependencies, local
   workspaces, lockfile, subprocess/nonzero status, and reproducible artifacts
   with an admitted workspace. Host `tools/cargo-dunit` is a distinct SDK
   convenience tool, not Cargo installed in Dunit.
5. Registry HTTPS and Git dependencies require separately authorized strict
   transport, authenticated peers and real entropy. Offline Cargo must not
   require blanket network/administrator permission. AArch64 std/host build
   requires its own ABI profile and guest tests; the witness is x86_64-only.

No claim of a native rustc executable, native Cargo, full std, unwind,
network, Linux binary compatibility, or ARM support follows from stage 0.

## Recorded stage-0 qualification

2026-12-29: offline upstream `core`, `compiler_builtins`, `alloc` and fixture
release build succeeded under the exact pinned compiler. Resulting static ELF
(48,792 bytes, four load segments, 234 symbols) passed Dunit's static ELF
checker. Guest BIOS/TCG boot with the historical kernel below passed all three
required markers, no forbidden marker, exact UTF-8 bytes through the real
native pipe, rejected invalid input, process exit 0 and clean VFS handles.
This run uses ordinary compatibility-only boot entropy, not trusted entropy.
No network was exercised. The source-built current musl archive reproduced
identical bytes to the earlier qualified libc. Historical kernel evidence
must not be construed as a test of current kernel main.

| Qualification input/output | SHA-256 |
| --- | --- |
| Dunit musl libc archive (cd16d84424a4ee360659853b979c895868b6ecfe) | `4c018503f82c25b84898206260c2347ff4b5e54f61a284d550953e2e30b3a138` |
| Dunit musl crt1 | `0bf7d10e84d9503a9790717c993f6b0a3da8e664c4b95afe1ac8b1c80288f9a1` |
| Rust static archive | `5e7d86d5830680273e96e11baa9697f284f3de42eb260c5291055d44b218c763` |
| Statically linked witness | `3c8366720b7947e6475371c2cd7514f7857fe005bce9d60440686bab49277582` |
| Historical kernel | `4379b10c46aa89621e577db7f8b8598505640804010b56d85b671ea325149320` |
| Historical fixture ISO | `5b9d6d2726432da1759d14efeeab194800b6113bb22980d45bc00a446a22e39c` |

Current-main replay (source d5b2f9cc5ac157a24132929414e6e201c3fa940e): newly built kernel SHA256 `74bb69c9736f2eaee754a7a30f4fd22b1288bf39c20af470717110bedfeea87d`, combined native test ISO SHA256 `d78ec570fde5e6c3056b60dc03ca3aac73b1f741fcdde6ba9fa3f6177d32d2cc`. This exact witness again returned exit 0 and clean VFS handles, with all required markers satisfied. The combined fixture used only ordinary boot-local assets and no network.
