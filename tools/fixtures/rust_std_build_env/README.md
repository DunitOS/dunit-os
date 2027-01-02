# Build-environment paths in experimental Dunit Rust std

On a fresh **private** [stage-10](../rust_std_capture/README.md) sysroot, this opt-in module supplies the path-list codecs, temporary-directory location and process home location used by build tools. It does not expose a guest compiler.

- The PATH list separator is `:`, as in libdunit's executable search. The codecs preserve leading, adjacent and trailing empty components, relative components, spaces and original OS-string bytes; a component containing `:` cannot be joined. Borrowed splitting does not allocate. Parsing is not authorization: this does not change the Dunit executable search policy or make std Command search PATH.
- `std::env::temp_dir()` honors a nonempty `TMPDIR`; its fallback is Dunit musl's `P_tmpdir` (`/tmp`), a MemFS base directory. It does not create, sanitize or authorize a path.
- `std::env::home_dir()` returns a nonempty process `HOME`, as supplied by the installed session. With no such value it returns None; there is no invented UID or passwd database lookup. `current_exe()` remains unsupported.
- The guest test calls the public Rust APIs, checks a raw non-UTF-8 list from native libc without trying to open a non-UTF-8 file, spawns an absolute-path child with explicit PATH/HOME/TMPDIR, and verifies that the child creates a real file containing the expected NUL and non-UTF-8 payload. It removes the file and directory. This is not a compilation or package-installation test.

## Replay

1. Reproduce the pinned overlays and private sysroot in the stage-10 README. Use the same native LLVM/CRT/libc/builtins/libunwind inputs, exact nightly and offline std vendor.
2. Run `python3 tools/fixtures/rust_std_build_env/apply-overlay.py --private "$O/private"`. It verifies the prior selectors and process implementation and will not apply twice.
3. Build from a **new CARGO_TARGET_DIR**: set `RUSTC="$O/private/rustc-wrapper.sh"` and run the pinned host Cargo with `-Zbuild-std=std,panic_abort -Zbuild-std-features=compiler-builtins-mem -Zjson-target-spec build --release --bins --offline --locked --target "$O/private/x86_64-unknown-dunit.json" --manifest-path tools/fixtures/rust_std_build_env/Cargo.toml`. Build stage-10's other programs against this same sysroot for regressions.
4. In a disposable Minimal initrd overlay, put the new ELF at `/app/rust_std_build_env`. Use the normal `tools/qemu_test.py` with `--markers-file tools/fixtures/rust_std_build_env/markers.json --cpus 2 --accel tcg --qmp-transport stdio` in BIOS and UEFI. Keep the existing stage-10 suite intact.

No production sysroot, image profile, syscall, capability or on-disk format changed. In-guest `rustc`, `cargo build/test`, proc macros and broad filesystem/process support remain unqualified.
