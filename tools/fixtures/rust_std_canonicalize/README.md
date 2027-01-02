# Experimental public Rust std canonical path resolution

Private follow-on to rust_std_command_stdio. Native musl's upstream realpath
used readlink, which is not supported on Dunit. The accompanying native
adapter walks real lstat metadata and a single cwd snapshot. It verifies
every component before consuming "." or "..", including directory
requirements for intermediate and trailing slashes. It never fabricates
a canonical path for a missing node. The current native filesystem has no
symlink traversal; a future actual symlink is rejected (ENOTSUP), not silently
treated as a canonical spelling. Logical mount names are retained; no
inode-identity or race-free path-open claim.

The adapter enforces the published native 256 counted UTF-8 bytes for input
and resolved path. The POSIX caller-buffer and allocated-result interfaces
both work. Failures do not write partial output. The private Rust wrapper
calls the actual native realpath ABI, verifies its returned pointer, bounded
UTF-8 result and absolute path. It preserves the previous Unsupported
fd-backed Dir boundary rather than accidentally activating the upstream
generic path-only fallback. `current_exe`, file locking, permissions/
mtime, and atomic replacement rename still require separate native contracts.

The C fixture under userspace/ctests/musl_realpath.c exercises the ordinary
native libc wrapper, including a real nested exactly-256-byte name,
257-byte refusal, missing and non-directory intermediates, allocated result,
cwd/root and cleanup. The Rust guest child creates source.rs and emits its
real canonical name; the parent canonicalizes, reads and verifies the actual
file, checks errors and unsupported Dir conversion, and removes all outputs.

## Replay

1. Build the exact accompanying musl fork change with its regular build-libc.sh
   in a fresh directory. The private fixture pins the exact static archive
   and CRT bytes from this build.
2. Reproduce the pinned previous private std overlays through
   rust_std_command_stdio (which requires the historical directory SDK as its
   intermediate pin). Apply `python3 tools/fixtures/rust_std_canonicalize/apply-overlay.py
   --private "$O/private" --native-sysroot "$DUNIT_SYSROOT"` (one command).
   It checks all earlier std/linker pins and the new native libc/CRT hashes.
3. Build the fixture and all previous Rust witnesses using the original pinned
   host nightly, Dunit CRT and native linker flags, with a new CARGO_TARGET_DIR.
   Build the stdio derived regressions last as documented in that fixture.
   Build musl_realpath through the ordinary Dunit compiler wrapper.
4. Add the executable and earlier C/Rust witnesses to a disposable Minimal
   test-only archive. Run the normal tools/qemu_test.py against both
   markers.json and tools/m6_musl_realpath_markers.json, in BIOS and UEFI,
   retaining all earlier marker requirements.
5. The host-only boundary test uses the same exact C adapter with a renamed
   symbol against real host filesystem lstat/getcwd:
   `cc -Drealpath=dunit_realpath -O2 -Wall -Wextra -Werror -c
   toolchains/dunit-musl/src/misc/realpath.c -o /tmp/dunit-realpath-host.o`
   (one command), then compile/link tools/test_musl_realpath_host.c with that
   object. This checks an actual symlink rejection, not Dunit symlink support.

No native rustc/Cargo, production std, general POSIX or physical hardware
qualification is claimed.
