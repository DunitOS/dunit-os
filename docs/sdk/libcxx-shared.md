# Shared libc++ experiment

This proof-of-concept builds `libc++.so.1` with the pinned LLVM 23.1.5
source and Dunit musl, then links a native PIE and user DSO against it.
It does not replace the default SDK, install a system runtime, or qualify
the full C++ standard library. The static bootstrap archive is not reused:
it has absolute relocations unsuitable for a DSO. Instead, the recipe
builds only the audited PIC objects of upstream `cxx_shared` and passes
those objects to native LLD with the exact existing shared runtimes.

## Build and link

Use Python 3.12+, CMake, Ninja, GNU `readelf`, the pinned LLVM source
archive and tools, and a prepared Dunit musl SDK sysroot. First build the
[compiler-rt builtins](compiler-rt-builtins.md), the
[native shared libunwind](libunwind-bootstrap.md), and
[shared libc++abi](libcxxabi-shared.md) packages over the same pinned inputs.
The new recipe checks their receipts, ABI identities and files. Source
extraction and object builds use temporary storage and do not download LLVM.

Set `LLVM_SOURCE_ARCHIVE`, `LLVM_BIN`, `SYSROOT`, `BUILTINS_PACKAGE`,
`LIBUNWIND_PACKAGE`, and `LIBCXXABI_PACKAGE` to those inputs. Choose an
existing writable parent outside the installed SDK and runtime packages:

```sh
python3 tools/test_cpp20_libcxx_shared_host.py
python3 tools/sdk/runtime/build_libcxx_shared.py \
  --source-archive "$LLVM_SOURCE_ARCHIVE" --sysroot "$SYSROOT" \
  --llvm-bin "$LLVM_BIN" --builtins-package "$BUILTINS_PACKAGE" \
  --libunwind-package "$LIBUNWIND_PACKAGE" \
  --libcxxabi-package "$LIBCXXABI_PACKAGE" --output "$OUT/libcxx-shared"
```

The result contains the versioned shared library, generated libc++ headers,
upstream license, a reproducible dependency receipt, and an isolated guest
overlay with all four shared runtime/bridge files. Native ELF verification
requires exact SONAME and dependencies, GNU RELRO, NOW and unwind headers;
RPATH, RUNPATH and text relocations are not accepted. The PIE must use the
native Dunit musl interpreter. The bridge must import the out-of-line
floating `std::to_chars` and `std::string::append` functions, so the test
cannot pass by using only header-inline code or a redundant `DT_NEEDED`.

## Guest check

```sh
python3 tools/qemu_test.py --build --image-profile full --accel tcg \
  --markers-file tools/cpp20_libcxx_shared_markers.json \
  --initrd-overlay "$OUT/libcxx-shared/overlay"
```

The PIE creates a vector of non-small strings. The user DSO reallocates
and mutates the vector, sorts the strings, and parses and formats numeric
arguments using `charconv`. The PIE checks the exact returned content
and destroys the DSO-allocated storage. The harness requires the expected
marker, exit 0 and clean VFS handles and rejects unexpected faults or panic.
Threads, synchronization, locale, filesystem, time-zone data, TLS lifetimes,
dynamic loading and broad library/SDK compatibility require separate
qualification.
