# Experimental public Rust std directory snapshots

This is a private, host-crossed extension to the stage-10 restricted std.
It requires the corrected native DunitOS bounded Readdir export and musl
directory adapter from the accompanying two-repository change.

- `std::fs::read_dir` now reads the actual Dunit musl directory snapshot.
  It copies records through `readdir_r` into a C-layout type with independently
  tested size/offsets. The snapshot is released before returning owned Rust
  entries. No private Linux or generic Unix target identity is selected.
- Names have at most 64 UTF-8 bytes, without truncation. An unrepresentable
  leaf causes EFBIG from the bounded native export; a full 1024-entry native
  snapshot causes EOVERFLOW because the path ABI has no continuation token.
  Longer names can still exist and be accessed directly subject to other
  native path/filesystem limits; no on-disk format changes.
- The entry's display path preserves the path given to `read_dir`.
  Metadata is looked up against the original absolute directory and remains
  independent of later cwd changes. It is not a directory-fd or inode-anchored
  lookup: concurrent rename/replacement can change what metadata is observed.
  The unstable `ReadDir::dir` capability conversion remains Unsupported,
  as do canonicalize, recursive remove, and rename from earlier stages.
- Public `FileType` uses the real snapshot's file, directory or device type.
  POSIX `fdopendir` and `dirfd` explicitly refuse unsupported fd-backed streams;
  failure neither consumes the caller fd nor yields a fake fd.
- Public witness launches an actual absolute-path child that creates outputs
  under its supplied `TMPDIR`; the parent iterates exact 63-byte/64-byte/
  UTF-8 names, checks sizes/types after its cwd changes, checks explicit
  overlong/missing/not-directory errors and removes the outputs.

## Replay

1. Build the corrected musl fork with its regular build-libc.sh and new sysroot
   directory. The pinned host compiler and input fork revision are recorded
   in the associated qualification receipt. Build the accompanying main OS
   candidate; its source pins are independent of historical stage-10 proofs.
2. Reproduce the private Rust stage-10 sysroot. Apply the separate
   `rust_std_build_env/apply-overlay.py` adapter to it for TMPDIR/HOME/PATH.
3. Run `python3 tools/fixtures/rust_std_directory/apply-overlay.py --private
   "$O/private" --native-sysroot "$DUNIT_SYSROOT"` (one command). The script
   checks the exact old adapter/linker hashes, corrected native libc/CRT hashes
   and updates only the private linker archive pin. Rebuild with a fresh
   CARGO_TARGET_DIR; the historical Rust stage-10 sources/pins remain unchanged.
4. Use the same pinned host nightly flags and native compiler support inputs as
   stage-10 and build this fixture with cargo `--manifest-path
   tools/fixtures/rust_std_directory/Cargo.toml` (one option).
5. Build the main-repo `musl_dir` test through the ordinary Dunit compiler
   wrapper. Run both markers files via `tools/qemu_test.py` in BIOS and UEFI,
   with an isolated Minimal test archive and no physical disks. Re-run every
   historical capture/env/fs/thread witness against the new private sysroot.

No native guest compiler driver, native Cargo, full std, fd-backed directory
iteration, physical disk or real hardware qualification is asserted.
