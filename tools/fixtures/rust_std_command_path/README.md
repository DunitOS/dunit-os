# Experimental public Rust std Command PATH

Private host-crossed Dunit std extension on top of the previous environment and
directory witnesses. Uses the existing native POSIX spawn adapter and kernel
SpawnArgs transaction, not Linux execve or a shell.

- For a bare program name, resolve only the ordered absolute search directories
  from the captured *child* PATH. Reuse the exact existing
  `userspace/libdunit/src/exec_path.rs` policy source; empty, dot and relative
  search entries do not grant implicit execution from cwd. Missing/cleared PATH
  returns NotFound. A direct, explicitly slash-containing path bypasses PATH;
  a relative literal is resolved by the native child cwd applied before ELF
  loading. Parent cwd and environment stay unchanged.
- The captured snapshot is shared between search and delivered environment:
  `Command::env("PATH", ...)`, `env_clear`, and `env_remove` are respected.
  Native `posix_spawnp` uses the parent's live PATH, so it cannot implement
  this Rust operation. Attempt the real native `posix_spawn` with each
  absolute candidate; no separate check-then-execute lookup. ENOENT and
  ENOTDIR continue; EACCES is preserved if no later candidate succeeds.
  Other native errors stop lookup; no fallback to another binary after an
  invalid ELF/directory error. No broad permission check is synthesized.
- The kernel's established 16 argv / 16 env, 128 UTF-8 bytes per string and
  path bounds remain. A child receives the requested argv[0], not the
  absolute resolved ELF path. No new capability, process identity or ABI.
- The actual guest fixture creates two different helper executables under
  distinct native temporary directories; seven child executions verify
  the concrete chosen ELF, argv bytes, PATH and cwd, and the fixture checks
  missing/removed/cleared PATH, false implicit CWD, invalid ELF, invalid
  directory and argument bounds. All output files are safely removed.
- The earlier stage-10 rejected bare names altogether. The two derived
  regression witnesses update *only* those two obsolete rejection assertions
  to missing-PATH NotFound, leaving the historical fixtures and proof intact.

## Replay

1. Reproduce the exact previous restricted std stage-10 sysroot, then apply
   `rust_std_build_env/apply-overlay.py` and
   `rust_std_directory/apply-overlay.py` with its exact corrected static SDK.
2. Run `python3 tools/fixtures/rust_std_command_path/apply-overlay.py --private
   "$O/private"` (one command); it verifies all earlier input digests and the
   actual shared policy source before copying it into the private sysroot.
   Run `python3 tools/fixtures/rust_std_command_path/derive-regressions.py`
   to verify the two derived source files. Build all bins with the same pinned
   host nightly and flags as previous stages and a clean CARGO_TARGET_DIR.
3. Stage `rust_std_command_path`, `path_tool_a`, `path_tool_b`, the derived
   capture/command regressions as `/app/rust_std_capture` and
   `/app/rust_std_command`, and earlier C/Rust programs in a test-only
   Minimal archive. Boot it with the unchanged `tools/qemu_test.py` and
   markers.json in BIOS and UEFI; retain all previous markers and actual
   exit/cleanup checks.

No native guest compiler or Cargo is built by this fixture. In particular,
`std::env::current_exe()` remains unsupported: the current startup ABI lacks
an authoritative executable path and argv[0] may be a bare name or alias.
Stdio beyond pipes, file locks/mtime, atomic rename, native proc-macro loading,
and large compiler argv/env invocations remain independent prerequisites.
