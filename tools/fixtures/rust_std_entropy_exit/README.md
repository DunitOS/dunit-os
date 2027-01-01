# Dunit Rust std PAL stage 5: trusted entropy and native process exit

Pinned Rust nightly 2026-12-26 rustc commit
`6f5af70d544a37fcfaffeca6e18b7dd13ba9deaf`. The explicit x86-64 native
target remains `target_os=dunit`, `target_env=musl`; it is not Linux.
Generate the previous stages in order, then use
`make-upstream-overlay.py --rust-src <pinned-source> --stage4-overlay <stage4> --output <fresh-directory>`.
The script checks hashes of the existing pinned selectors and produces
six files: the raw entropy/exit implementations and upstream selectors,
plus the Dunit environment constants.

The witness calls the same raw implementations from a no_std Rust staticlib
and uses the actual native musl C ABI and CRT. It is not a full Rust std
or compiler program. The raw build used the pinned Rust core and native
compiler_builtins metadata/archive pairs, the actual SDK and the
native musl CRT. For a fresh build, use the same pinned offline Cargo
`-Zbuild-std=core -Zjson-target-spec` route as the stage-4 witness, then
link `main.c` and `librust_dunit_std_entropy_exit.a` through the native SDK
driver with `-Wl,-z,noexecstack,--gc-sections`.

## Actual native qualification

The same real ELF was inserted in a private Minimal test archive at
`/app/rust_std_entropy_exit`, with the exact source-built kernel from
OS main `608a19dace239c5db553da5d47ea9bb505131880`. Both actual QEMU
x86-64 TCG runs used qemu64, one CPU and 512 MiB RAM. They passed every
required marker and zero forbidden markers, with exactly two process exits
and two clean VFS-handle reports in each run:

- Trusted VirtIO RNG: 9000-byte fill across chunk boundaries, intact guards
  and zero-length operation; exit 0.
- No trusted entropy source: EAGAIN, buffer unchanged, zero-length succeeds;
  compatibility-only AT_RANDOM is not accepted as trusted random.
- Both boots: actual musl atexit callback executes and the Rust exit
  wrapper terminates the process with code 37.

| Actual artifact | SHA-256 |
| --- | --- |
| Native ELF (57,448 bytes, static ET_EXEC) | `911eb168de44dcbf31e287cfc4f138779499e4c67b36ace4f4242d45b1841037` |
| Native kernel | `b0de30a66c33dd9f1f05c2af8bbcc1738b9b42efe91614c31eccfc56a1ffe194` |
| Private fixture ISO | `5855b0e0c3053f7f2d63a977778aeefe599dc9dc93d44ad96c6962ec794f1c49` |
| Dunit musl libc | `4c018503f82c25b84898206260c2347ff4b5e54f61a284d550953e2e30b3a138` |

Use the official `tools/qemu_test.py` with
`tools/rust_std_entropy_exit_ready_markers.json` or
`tools/rust_std_entropy_exit_unavailable_markers.json`, with
`--image-profile minimal --cpus 1 --mem 512M --qemu-arg=-cpu --qemu-arg=qemu64 --accel tcg`.
The manifest controls actual trusted entropy hardware availability. The
private fixture is not a stock Minimal release ISO.

Public std HashMap, process, network, sync and TLS behavior are not
qualified. The full std build still requires a genuine narrow Dunit libc
target and correct native thread-local and synchronization selection.
Native rustc and Cargo remain unqualified.
