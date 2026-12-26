# Native Seek / Fstat / stat wire boundary

The common `native_file_meta` module reuses the actual VFS description's
`seek` implementation, including its signed offset and whence validation.
The caller supplies an authenticated pin; the module cannot resolve raw
numeric descriptors or obtain a path capability. The original x86 syscall
still checks the FD number and looks up the current process's descriptor
before calling it. Non-file descriptors still return ESPIPE for Seek and
EINVAL for Fstat, and missing descriptors still produce EBADF.

Both native 64-bit Dunit ABIs use the existing FileStat representation:
file type is u32 at offset 0, size is u64 at offset 8, total 16 bytes.
The new common serializer initializes the four padding bytes rather than
copying them from a Rust stack structure. No syscall number, layout, or
public ABI changes. Fstat, path Stat and FileCapability Stat all use the
same encoding. Path copying and normalization, FD authority, capability
RIGHT_READ verification, range/mapping validation and existing error
precedence remain in their original x86 caller. `StatRequest` validates
the whole numeric span, obtains real metadata and provides the completed
wire bytes to the caller's checked copy sink. No lock is held across
user memory writes.

The opt-in ARM64 private proof extends the existing Read grant mechanism
rather than inventing a Process, namespace permission or public FD. Trusted
bootstrap code opens the sole file in the actual supplied read-only VFS
archive and passes that owned description's identifier into an external
SDK-linked ELF. Seek/Fstat/Read operate on that same Arc. The external
fixture verifies signed SET/CUR/END seeks; failed negative, overflowing
and invalid-whence seeks preserve cursor; unauthorized descriptor EBADF;
real file-type/size bytes including zero padding at an unaligned address;
four EFAULT outcomes (null, overflowing span, RX, cross-page RW/unmapped)
without partial output; Fstat does not change cursor; real short read,
EOF and reposition/reading again. Exit(47) requires the expected
trap-result counters and final actual cursor/size, plus root/handle reclaim.
It is an optional additional queue job; the prior Read and Write fixtures
are not replaced and remain separately qualified. All fixture modules
remain absent from release images. This is native EL0 qualification of
shared file-metadata services on a scoped read authority, not production
ARM process admission, generic path Stat support, full FD syscall coverage
or an ABI advertisement.

Host test: `tools/test_file_caps_host.rs` exercises the common services on
a real DunitFS description including stale namespace descriptors and
retained pins, exact payload and padding, backend seek failures and
unchanged cursor even when the stat copy fails.

Private image: `tools/arm64_el0_probe_image.py --file-meta <ELF>`
requires the existing data root archive and permits all previous external
fixtures to run together. Use `tools/arm64_file_meta_markers.json` with
the complete fixture set and `tools/qemu_test.py` for both GIC types.
