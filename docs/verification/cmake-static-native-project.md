# Explicit native static CMake C/C++ project profile

The existing `dunit-cxx20-runtime-project` static and dynamic profiles are unchanged. The separate `dunit-cxx20-runtime-cmake-static-native` identity is explicitly selected with **both** `--cmake-static-native` and `--cmake-abi-modules`, and only with `--mode static`. Example with the previously qualified native static LLVM package chain:

```sh
python3 tools/sdk/dunit_cxx_runtime_project.py --mode static \
  --cmake-static-native --cmake-abi-modules /path/to/cmake-3.31.6/Modules \
  --sysroot /path/to/native-sysroot --source-root /path/to/project \
  --llvm-bin /path/to/llvm-23.1.5/bin --output /path/to/new/profile \
  --builtins-package /path/to/builtins --libunwind-package /path/to/libunwind \
  --libcxxabi-package /path/to/libcxxabi --libcxx-package /path/to/libcxx
DUNIT_LLVM_BIN=/path/to/llvm-23.1.5/bin cmake -S /path/to/project -B /path/to/build \
  -G Ninja -DCMAKE_TOOLCHAIN_FILE=/path/to/new/profile/toolchain-runtime.cmake
DUNIT_LLVM_BIN=/path/to/llvm-23.1.5/bin cmake --build /path/to/build
```

The native CMake platform is `Dunit`, not Linux, and the compiler uses the actual `x86_64-unknown-dunit` triple, with an explicit `__dunit__=1` marker until the pinned Clang target predefines one. Compiler identification and the real executable ABI try-compile remain enabled. The selected CMake 3.31.6 `CMakeCCompilerABI.c`, `CMakeCXXCompilerABI.cpp`, and `CMakeCompilerABI.h` are the only external ABI-input identities, each pinned by exact SHA-256. The matching source and its adjacent header are verified and staged by byte content into a private build temporary directory; no host CMake Modules include/search path is introduced. Normal project inputs remain confined to the source/build directories. A different CMake binary version is not asserted from these file hashes; the verified producer used real CMake 3.31.6.

This mode accepts explicit C17/GNU17/GNU11 on the C launcher and C++17/C++20 on the C++ launcher, and compile-only `-fPIC`. The same explicit static profile admits the narrow C/C++ visibility, section, exception and template-depth options used by the native QtCore build. AUTOMOC can request actual compiler predefines using the exact pinned CMake ABI source and already-fingerprinted runtime include roots; this cannot admit an arbitrary source or include directory. These flags are passed through to the pinned compiler, not dropped. It rejects conflicting or wrong-language dialects, unsupported flags, executable PIC/PIE requests, shared links, arbitrary host inputs and host paths, and changed ABI files. The generated toolchain uses real executable try-compile so a successful compile-only probe cannot silently stand in for linker support. `CheckPIESupported` honestly reports no explicit PIE or no-PIE capability through this narrowly supported driver; the default executable link is still validated native static ET_EXEC. No new public ABI or permissions are introduced. Meson and dynamic-link profiles are unaffected.

The normal `tests/fixtures/cpp20-cmake-static-native` fixture checks C and C++ ABI metadata (ELF64, pointer size, little-endian), builds C GNU11/C++17 PIC objects with real external global GOT relocations, produces a static native object archive via the SDK archiver, and links a static C++20 executable. The ordinary guest program validates cross-TU C/C++ calls, a typed exception originating in the PIC archive, and a real pthread start/join. The host archiver/ranlib create symbol indexes only; the SDK validates native ELF members before linking. Native execution is checked with `tools/cpp20_cmake_static_native_markers.json` on the existing terminal-mode QEMU kernel; no QtCore feature or physical/ARM/shared/PIE claim is made. The usual adapted musl `brk` fallback diagnostics remain outside this build-profile change.

The standard parser and workload tests continue to exercise the strict existing path. Added parser tests cover only the explicit static-CMake mode, pinned source identity, refusal of outside-source/lookalike input and module-directory includes, wrong language flags, PIC-on-link, dynamic/PIE and modified pin/header rejection. The native proof additionally uses the real pinned SDK CLI and actual CMake compile/link logs; no CMake ABI/PIC cache variables are preset. This is a prerequisite for future QtCore configure, not a QtCore port or qualification of all Qt library/syscall features.
