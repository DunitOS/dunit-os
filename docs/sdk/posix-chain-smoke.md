# Native C/C++ POSIX integration smoke

This opt-in SDK fixture combines three Dunit facilities in one transaction
instead of replacing the existing `getrandom`, signal, and descriptor IPC
suites. Compile the C adapter against the generated Dunit syscall header
and link it with the C++20 consumer through the unmodified bootstrap
profiles. Both the static executable and native musl PIE spawn a second
instance of the same executable.

1. The parent obtains a 16-byte opaque payload from `getrandom` and writes it
   into a pipe. It explicitly closes the pipe descriptor in the child spawn
   plan so the child cannot receive it by inheritance.
2. The child blocks `SIGUSR1`, installs its handler, and sends a ready
   message. The parent checks the kernel-reported sender PID, queues
   `SIGUSR1`, and sends the pipe read end and expected payload over native
   descriptor IPC.
3. The child verifies the kernel-reported sender, descriptor count and
   `FD_CLOEXEC`. It verifies that the signal is still pending, calls
   `sigsuspend` and observes delivery and `EINTR`, then restores the original
   mask. Only then does it read the transferred pipe, compare the opaque
   payload and verify EOF. The parent reaps the child and requires exit 0.

The entropy bytes are never logged or assessed for randomness. The check is
functional only. This smoke does not qualify C++ library features, shared
objects, cross-DSO exceptions or the full P0.2/P0.3 runtime milestone.

Use Python 3.12+, GNU `readelf`, a prepared Dunit musl SDK sysroot and its
native C driver, plus the same pinned Clang and LLD as the
[bootstrap SDK](standalone.md#c20-bootstrap). From the repository root,
set `SYSROOT`, `LLVM_BIN`, and `OUT`, with `OUT` an existing writable
directory outside the SDK:

```sh
python3 tools/prepare_cpp20_posix_chain.py \
  --sysroot "$SYSROOT" --llvm-bin "$LLVM_BIN" --output "$OUT/posix-chain"
python3 tools/qemu_test.py --build --image-profile full --accel tcg \
  --markers-file tools/cpp20_posix_chain_markers.json \
  --initrd-overlay "$OUT/posix-chain/overlay"
```

The preparer saves compiler/link traces and enforces the static or PIE
native ELF profile. The PIE must request the native musl interpreter with
`libc.so` as its sole dynamic dependency, GNU RELRO, and no RPATH/RUNPATH.
The disposable guest overlay checks expected output, exit statuses, clean
VFS handles, and no unexpected user fault or panic. The normal image and
default SDK link inputs are unchanged.
