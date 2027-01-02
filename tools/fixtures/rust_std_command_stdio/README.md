# Experimental public Rust std file and null redirection

Private follow-on to rust_std_command_path. The existing native spawn
transaction applies child-only descriptor actions before closing inherited
CLOEXEC descriptors. This adds the supported file and null cases without
new public raw-fd interfaces, new rights, or a Linux process fallback:

- `Stdio::from(File)` obtains an owning atomic F_DUPFD_CLOEXEC duplicate at
  fd >= 3, keeping it alive through the spawn attempt(s). The native action
  duplicates it into child fd 0/1/2. Sources cannot be overwritten by earlier
  stdio actions; the child's target stays open and the extra CLOEXEC fd is
  closed after actions. The native open description's shared cursor is
  retained. The parent descriptor table is not remapped.
- `Stdio::null()` uses a child-only native addopen for /dev/null, read-only
  for stdin and write-only for outputs. It never creates or truncates a
  regular file, including during unsuccessful PATH attempts. No fake EOF
  or suppressed output is synthesized in Rust.
- Pipe and inherited stdio behavior is unchanged. The two still unsupported
  parent-stream alias variants explicitly return Unsupported.
- The guest test uses three actual file streams with binary payloads, native
  shared cursor observation, a file stdout with captured stderr, 2 MiB
  combined actual writes to /dev/null and EOF on null stdin, and four
  failing spawn transactions without changing file contents or leaking
  descriptors. Prior native tests remain; derive only the old unsupported
  assertions for file/null to still-unsupported alias cases.

## Replay

First reproduce the private sysroot through rust_std_command_path. Run
`python3 tools/fixtures/rust_std_command_stdio/apply-overlay.py --private
"$O/private"` (one command); the generator checks exact prior source pins.
Run derive-regressions.py and build the fixture with the previous pinned
host nightly, native static SDK, and fresh target directory. Build the
prior unaffected witnesses against the same final sysroot; since the two
regression bins have shared names, build this crate last and verify their
dependency files point to this directory before staging them as
/app/rust_std_capture and /app/rust_std_command. Execute the new marker
contract and every prior regression via the regular tools/qemu_test.py on
a disposable, non-installing Minimal overlay. No native rustc/Cargo,
current_exe, general raw fd, or a complete std port is claimed.
