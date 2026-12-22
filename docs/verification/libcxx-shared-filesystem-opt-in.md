# Opt-in native shared libc++ filesystem package

This producer option has a [separate native worker qualification](cxx-runtime-workload.md#separate-shared-filesystem-native-qualification)
for current musl. It is not a default shared runtime or an installed SDK
package. The shared core remains filesystem-off by default and its
configuration and receipt are unchanged. To prepare a **separate**
package, select the verified Dunit producer sysroot and matching
compiler-rt builtins, shared libc++abi and libunwind. Upstream CMake
probes require whitespace-free producer paths; the relocated installed
SDK with spaces is for the later consumer link, not for this command.
Enable filesystem only for the new output directory:

```sh
python3 tools/sdk/runtime/build_libcxx_shared.py \
  --source-archive "$LLVM_SOURCE_ARCHIVE" --llvm-bin "$DUNIT_LLVM_BIN" \
  --sysroot "$PRODUCER_SYSROOT" --builtins-package "$BUILTINS" \
  --libcxxabi-package "$SHARED_ABI" --libunwind-package "$SHARED_UNWIND" \
  --filesystem --output "$SHARED_FILESYSTEM_CXX"
```

The recipe checks the exact sysroot and package receipts. The current
`native-tls-7492af8` family must use its own libc/loader pair and native
TLS-aware shared libc++abi receipt, linked to the exact paired static ABI
archive. Never mix the earlier `stock-da0463d6` core ABI/loader or
filesystem artifacts with it. The shared **core** and the filesystem-enabled
worker were qualified in different images; their providers have the
same SONAME and must not be mixed.

The pinned source builds the actual upstream shared PIC target, including
the optional directory-entry, directory-iterator and operations objects.
The producer checks the requested filesystem mode of its generated
headers, requires strong out-of-line filesystem ELF definitions, and
records the selected variant separately. It preserves the same SONAME
(libc++.so.1), explicit native libc/libc++abi/libunwind dependencies,
RELRO, W^X and immediate binding. Do not stage both providers of the same
SONAME in one overlay or replace the core package under an existing test.

An inventory from the already verified **static** filesystem build found
all strong undefined references of its six filesystem translation units
in the existing native provider set. This checks symbol availability
only. Known libc operations whose Dunit semantics are not covered by the
worker fixture remain unqualified; no syscall, policy or runtime stub
is added.

The dedicated guest uses `libc++.so.1` SHA-256
`3b3edf91b15e2ea67a83c746a3d4fc66ac1a26a139edbdb5fdf095e9fd4a76a7`
and producer receipt SHA-256
`ec8b69fc35e04f34d799aaa26196fa84ab0978d8f02459d373d7d91c73e8fb6a`.
The producer's separate standard-library smoke executables were host-link
checks only and were not packed into this filesystem guest. The versioned
worker bridge instead imports all five checked out-of-line filesystem
functions from the selected provider. The guest qualifies only the owned
scratch-record operations described in the mixed workload, not general
permissions, symlinks, times, persistence or timezone support.
