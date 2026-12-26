# Shared native VFS Read

Native syscall Read retains its original x86 process FD authorization and
numeric descriptor/zero-count/range precedence. The VFS branch now uses
`kernel/src/native_read.rs`: a bounded numeric-vetted request, trusted
open-description pin, real `OpenFile::read`, and the caller's checked mapped
copy. Non-VFS targets (PTY, stdin, pipes, packets, sockets, WaitSet,
display-fence) still use their existing production paths. Native errno
conversion is moved unchanged, including all VFS errors used by other
existing x86 calls.

The shared read helper has no raw descriptor namespace lookup, process
identity or user-pointer dereference. The caller must own the resolved
open description and preserve actual user mapping authority while copying.
The normal 64 KiB user-copy cap remains common. Kernel allocation happens
before the pin/backend read and is fallible (ENOMEM), outside mapping or
backend lock scopes. The backend's byte count is bounded against the
buffer before serialization. Zero count and EOF copy no bytes. The existing
file cursor semantics are intentional: once the backend read has completed,
an unsuccessful user copy reports its error while the open description's
cursor remains advanced. Rewinding an independently shared open description
could discard another consumer's progress, so this milestone does not
introduce a pretend transactional read.

The original x86 host VFS/DunitFS test suite now includes the real shared
read path over an actual backend open description, cursor progress,
short/EOF, validation rejection, failed mapped sink, and pin surviving
removal of its numeric namespace descriptor. The existing ownership,
capability and installation regressions are retained.

## Private ARM native proof

The AArch64 fixture receives an actual single granted VFS open description
from the sole ordinary data entry in a supplied DUNITRD1 test root archive.
The kernel uses the real shared read-only namespace, open_path, pin_file
and MemFS source data. The guest's first register contains that genuine
descriptor identifier; only this exact ID is accepted, and the fixture
never resolves a raw guest ID against the global VFS table. This is a
deliberate private grant, not general Process, FD table, Open/Close or
filesystem authority. The guest verifies sequential actual bytes, a denied
foreign descriptor (EBADF), cap (EINVAL), numeric/null and mapped faults
(EFAULT), no partial prefix write when the destination crosses an unmapped
page, legacy cursor advancement, short read, zero count and EOF. It invokes
the terminal proof Exit(45) only after all nine real Read calls pass.
The kernel then reclaims the numeric open descriptor and backend handle
before verifying the prior address-space allocation count.

Build the external fixture with real libdunit:

    CARGO_TARGET_DIR=build/read-fixture-target cargo rustc --locked --release \
      --manifest-path tools/fixtures/arm64_read_service/Cargo.toml \
      --target aarch64-unknown-none-softfloat -Z build-std=core,alloc \
      -Z build-std-features=compiler-builtins-mem -- \
      -C link-arg=-z -C link-arg=max-page-size=0x1000 \
      -C link-arg=-z -C link-arg=noexecstack

Create its ordinary data archive with the existing packer:

    python3 tools/fixtures/arm64_read_service/make_archive.py build/read-root.bin

Use optional `--read` and `--archive` in the private
`tools/arm64_el0_probe_image.py`, together with the existing native call,
fault, timeout, stack and clock fixtures. The `arm64_read_service_markers.json`
manifest checks the real archive and VFS root, Exit(45), reclamation, previous
private probes and other common runtime qualifications. A default kernel
does not execute these modules, even with its ordinary read-only VFS
boot qualification enabled.

This shows genuine shared Read logic executing via a private QEMU EL0 grant,
not production ARM process dispatch, ordinary user-created file descriptors,
write support, a complete AbiQuery contract or physical hardware support.
