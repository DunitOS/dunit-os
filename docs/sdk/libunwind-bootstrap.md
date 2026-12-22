# Static LLVM libunwind bootstrap

The opt-in recipe builds upstream libunwind 23.1.5 for x86_64 Dunit musl.
It verifies a static C++20 program that walks native DWARF frames through
the ordinary ELF program headers exposed by musl's `dl_iterate_phdr`.
It does not replace the default SDK, install into a sysroot, or qualify
shared libunwind, cross-DSO exceptions, signal frames, or unwinding on
multiple threads.

Use a prepared Dunit musl sysroot, CMake 3.20 or later, Ninja, GNU readelf,
Python 3.12 or later and the official
[LLVM 23.1.5 release](https://github.com/llvm/llvm-project/releases/tag/llvmorg-23.1.5).
Verify the release packages using LLVM's verification instructions. The
recipe checks the `llvm-project-23.1.5.src.tar.xz` SHA-256 and exact version
tokens from the selected Clang, LLD and LLVM archive tools. It does not
download dependencies. Run it from a Dunit OS source checkout; it uses the
checked-in smoke fixture.

```sh
python3 tools/sdk/runtime/build_libunwind.py \
  --source-archive "$LLVM_SOURCE_ARCHIVE" --llvm-bin "$LLVM_BIN" \
  --sysroot "$DUNIT_SYSROOT" --output "$UNWIND_OUTPUT"
```

The output must be a new directory outside the selected sysroot and sealed
SDK. It contains `lib/libunwind.a`, upstream headers under `include/`, the
LLVM license, and `build.json` with the recorded source, selected sysroot
and output identities. The library uses the musl implementations in
`libc.a` rather than separate `libdl`, `libpthread` or host runtime
libraries. The test executable is under `overlay/app/cpp20_unwind_static`.

The test uses the SDK's static target/link settings, adding LLD's
`--eh-frame-hdr` for the indexed DWARF frames. It verifies the native ELF
shape, actual linked LLVM archive member and `PT_GNU_EH_FRAME` before
publishing the package. The C++ callback matches three exact return PCs in
order across a frame-pointer-free assembly bridge with explicit CFI; merely
finding an `.eh_frame` section or reporting a nonempty stack is not enough.

Run the fixture with the standard full developer test image:

```sh
python3 tools/qemu_test.py --build --image-profile full --accel tcg \
  --markers-file tools/cpp20_unwind_markers.json \
  --initrd-overlay "$UNWIND_OUTPUT/overlay"
```

Keep the existing native dynamic-loader and C++ profile suites alongside
this smoke. The full C++ runtime, generic exception handling and unwinding
through other images remain separate integration work.
