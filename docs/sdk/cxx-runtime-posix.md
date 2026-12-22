# C++20 runtime and native POSIX transaction

This opt-in mixed C/C++ fixture complements the
[standalone POSIX chain](posix-chain-smoke.md). It exercises a single data
transaction through both the [installed static C++20 runtime profile](cxx-runtime-static.md)
and an explicitly linked native PIE with the qualified shared LLVM libraries.

The parent creates a private pipe, writes an opaque 16-byte `getrandom` token
plus four decimal inputs, closes the writer, and excludes the read descriptor
from the worker's spawn actions. The worker first verifies the descriptor was
not inherited. After a kernel-attributed ready message, the parent queues
`SIGUSR1`, then sends the read descriptor over the SDK's native descriptor IPC.
The worker checks the kernel-reported sender PID and `FD_CLOEXEC`. It verifies
that the signal remained pending, then suspends with it unblocked and checks
`EINTR` and the real signal sender PID from `SA_SIGINFO`.

Only then does the worker read the complete bounded request from the pipe
through EOF. LLVM libc++ parses floating-point values with `std::from_chars`,
sorts the resulting quarter-unit integers in a `std::vector`, and returns a
`std::string` reply over native IPC. The parent checks the kernel-reported
worker PID, exact token, exact canonical result `6,8,9,15`, and normal child
exit. The token is not logged or used as a cryptographic authenticator.
Sender attribution is Dunit kernel metadata and the token correlates this
one process-local test transaction.

Use an installed SDK with the opt-in static profile utility and its generated
profile. Build or locate the matching native [shared libunwind](libunwind-shared-bootstrap.md),
[shared libc++abi](libcxxabi-shared.md), and [shared libc++](libcxx-shared.md)
outputs for that SDK's musl sysroot and LLVM version. The prepared output has
a fixture overlay, build receipt and compile/link traces; it does not change
the SDK, runtime input directories, image defaults, or public ABI.

```sh
python3 tools/sdk/runtime/prepare_runtime_posix.py \
  --sdk "$SDK" --static-profile "$CXX_RUNTIME_STATIC_PROFILE" --llvm-bin "$LLVM_BIN" \
  --shared-unwind-package "$SHARED_UNWIND_OUTPUT" --shared-abi-package "$SHARED_ABI_OUTPUT" \
  --shared-cxx-package "$SHARED_CXX_OUTPUT" --output "$RUNTIME_POSIX_OUTPUT"

python3 tools/qemu_test.py --build --image-profile full --accel tcg \
  --markers-file tools/cpp20_runtime_posix_markers.json \
  --initrd-overlay "$RUNTIME_POSIX_OUTPUT/overlay"
```

The static variant uses the installed driver's normal compile/link commands.
The PIE uses explicit checked-in SDK link settings and exact DSO receipts,
not an installed shared-profile generator. The build verifies selection of
the static libc++ `charconv` object, actual C and C++ runtime imports, and exact
native PIE interpreter/needed libraries with RELRO and eager binding. In the
guest, each mode must exit zero with clean VFS handles. This is not a test of
entropy quality, transport across a trust boundary, general POSIX or C++
conformance, or any C++23 feature.
