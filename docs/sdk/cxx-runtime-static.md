# Opt-in static C++20 runtime SDK profile

The standalone SDK includes a separate `tools/sdk/dunit_cxx_runtime.py`
utility. It creates a static C++20 profile for the qualified LLVM builtins,
libunwind, libc++abi and narrow libc++ packages. This is not the regular C or
Rust SDK, the default C++ bootstrap profile, or the CMake/Meson cross files.
No runtime archive or compiler is added to the default SDK bundle.

## Prepare and generate

Build the four packages in a compatible OS checkout using the pinned LLVM
tools and **the same native musl sysroot** you will use with the profile:

- [compiler-rt builtins](compiler-rt-builtins.md)
- [static libunwind](libunwind-bootstrap.md)
- [static libc++abi](libcxxabi-static.md)
- [static libc++](libcxx-bootstrap.md)

Use Python 3.11+ and the pinned LLVM distribution. Keep the externally built
runtime packages outside the sealed SDK. You can put the SDK, package
directories and profiles under one writable parent so the group moves
together. Set `SDK` to the installed SDK root, `LLVM_BIN` to the verified
distribution's `bin` directory, and the package variables to the four
producer output directories. With an existing writable profile parent:

```sh
PROFILE="$KIT/profiles/cxx-runtime-static.json"
RUNTIME_CXX="$SDK/tools/sdk/dunit_cxx_runtime.py"
python3 "$RUNTIME_CXX" generate --sysroot "$SDK/sysroot" --llvm-bin "$LLVM_BIN" \
  --builtins-package "$BUILTINS_PACKAGE" --libunwind-package "$LIBUNWIND_PACKAGE" \
  --libcxxabi-package "$LIBCXXABI_PACKAGE" --libcxx-package "$LIBCXX_PACKAGE" \
  --output "$PROFILE"
```

The profile stores only relative SDK and package directories. After a
collective move, update `SDK`, `RUNTIME_CXX` and `PROFILE` to the new
locations. Generate a new profile if the SDK or packages move separately,
or after any input changes. The validation pins the target, LLVM version,
source receipt, inter-package link identities, native startup objects and
libc, and the contents of the musl, libc++ and Clang resource header trees.
These checks establish input consistency, not publisher authenticity.

## Compile and link

From an external writable build directory:

```sh
python3 "$RUNTIME_CXX" compile --profile "$PROFILE" --llvm-bin "$LLVM_BIN" \
  --trace -o main.o main.cpp
python3 "$RUNTIME_CXX" link --profile "$PROFILE" --llvm-bin "$LLVM_BIN" \
  --trace -o app main.o
```

The commands revalidate the profile before publishing an output. The compiler
enables exception handling and RTTI with restricted native header inputs.
The linker takes native application objects only and selects the four
verified static archives plus Dunit musl and native CRT explicitly; it
does not search host libraries. The result is a static native ET_EXEC.
To add files, compile each C++ source into a native object and list them
in the link step. This is a fixed profile, not a general flag passthrough.

## Guest verification

Use [the external example](../../tests/fixtures/cpp20-runtime-static/main.cpp)
as `main.cpp` above, save its linked output as `app/cpp20_runtime_static`
under an overlay, and run in the developer checkout:

```sh
python3 tools/check_userspace_elf.py "$OVERLAY/app/cpp20_runtime_static"
python3 tools/qemu_test.py --build --image-profile full --accel tcg \
  --markers-file tools/cpp20_runtime_static_markers.json --initrd-overlay "$OVERLAY"
```

The sample checks STL strings/sorting/charconv, 128-bit compiler helpers,
and typed exception delivery with RAII cleanup. This does not qualify shared
objects, threads, C++ TLS destructors, filesystem or other untested standard
library features, C++23, or the complete target runtime.
