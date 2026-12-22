# Static LLVM libc++ bootstrap

This opt-in Dunit musl profile builds the upstream LLVM 23.1.5 static
standard library and generates its matching headers. It qualifies a small
native C++20 program using vector allocation, range sorting, strings, and
integer and floating-point conversion. It is not a full libc++ port, a
shared-library profile, or the default SDK toolchain.

Use the same pinned
[LLVM release](https://github.com/llvm/llvm-project/releases/tag/llvmorg-23.1.5)
and prepared native musl sysroot for all packages. Verify LLVM's release
archives using the upstream instructions. Run the recipe from the Dunit OS
source checkout with Python 3.12+, CMake 3.20+, Ninja and the LLVM binaries.
The following package directories are produced by the isolated runtime tools:

- `BUILTINS_OUTPUT`: `tools/sdk/runtime/build_compiler_rt.py`.
- `UNWIND_OUTPUT`: `tools/sdk/runtime/build_libunwind.py`.
- `CXXABI_OUTPUT`: `tools/sdk/runtime/build_libcxxabi.py`, using those same
  builtins and libunwind packages.

```sh
python3 tools/sdk/runtime/build_libcxx.py \
  --source-archive "$LLVM_SOURCE_ARCHIVE" --llvm-bin "$LLVM_BIN" \
  --sysroot "$DUNIT_SYSROOT" --builtins-package "$BUILTINS_OUTPUT" \
  --unwind-package "$UNWIND_OUTPUT" --cxxabi-package "$CXXABI_OUTPUT" \
  --output "$LIBCXX_OUTPUT"
```

The recipe checks the upstream source SHA-256, tools' versions, dependency
archive digests and compatible build receipts. It does not fetch files or
modify an SDK installation. It writes `lib/libc++.a`, matching
`include/c++/v1` headers, LLVM's license and a build receipt to a new directory.
The source build uses LLVM libc's shared charconv implementation headers, not
LLVM libc as the system libc: the executable uses only Dunit musl C runtime
files and the named native C++ runtime archives. The end-to-end ELF check
also requires actual selected libc++, libc++abi and LLVM libunwind archive
members, not just header-only template instantiations.

Filesystem, localization, wide characters, random-device and timezone
database support are excluded from this default bootstrap. For disposable
file operations, see the [opt-in filesystem profile](libcxx-filesystem.md).
Threaded algorithms,
exceptions, RTTI, and DSO behavior are not qualified by this fixture.
Use a full developer test image for the static smoke:

```sh
python3 tools/qemu_test.py --build --image-profile full --accel tcg \
  --markers-file tools/cpp20_libcxx_markers.json \
  --initrd-overlay "$LIBCXX_OUTPUT/overlay"
```

Keep the separate compiler-rt, libunwind, libc++abi and native loader
regressions alongside this smoke.
