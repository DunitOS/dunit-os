# Opt-in C++20 SDK runtime cross files

The installed SDK can generate CMake and Meson cross files for a named project
source tree and a pinned set of separately built LLVM runtime packages. This
is distinct from the existing C/C++ bootstrap modes and the default SDK. The
static mode supports an executable with internal static archives. Dynamic
mode supports a native PIE and same-build-directory, versioned C++ DSOs.
The packages are explicit, not downloaded or installed into the guest by
the generator. This is a C++20 runtime integration slice, not complete libc++
coverage.

First install the SDK as described in the [standalone guide](standalone.md).
Use LLVM Clang/LLD 23.1.5, Python 3.11+, GNU readelf, Ninja and either CMake
3.19+ or Meson 1.3+. Use the same Dunit musl build to create the native
[compiler-rt](compiler-rt-builtins.md), [static libc++](libcxx-bootstrap.md),
[shared libc++](libcxx-shared.md), C++ ABI and unwinder packages. The static
and dynamic package chains must match the selected mode.

Set `DUNIT_LLVM_BIN` to the verified LLVM bin directory. Set `SDK` to the
installed SDK and `SRC` to the desired CMake/Meson project. For a small,
reproducible mixed C/C++ build, use `tests/fixtures/cpp20-runtime-project`.
Set `BUILTINS`, `UNWIND`, `ABI` and `CXX` to the package directories
for the selected mode, not the archives or shared libraries themselves.

```sh
export DUNIT_LLVM_BIN
mode=static  # or dynamic, with the corresponding package directories
profile="$OUT/$mode-profile"
python3 "$SDK/tools/sdk/dunit_cxx_runtime_project.py" \
  --mode "$mode" --llvm-bin "$DUNIT_LLVM_BIN" --sysroot "$SDK/sysroot" \
  --source-root "$SRC" --output "$profile" --builtins-package "$BUILTINS" \
  --libunwind-package "$UNWIND" --libcxxabi-package "$ABI" --libcxx-package "$CXX"

DUNIT_RUNTIME_TRACE=1 cmake -S "$SRC" -B "$OUT/cmake-$mode" -G Ninja \
  --toolchain "$profile/toolchain-runtime.cmake" -DCMAKE_BUILD_TYPE=Release
DUNIT_RUNTIME_TRACE=1 cmake --build "$OUT/cmake-$mode" --verbose

DUNIT_RUNTIME_TRACE=1 meson setup "$OUT/meson-$mode" "$SRC" \
  --cross-file "$profile/meson-runtime.cross" -Dbuildtype=release
DUNIT_RUNTIME_TRACE=1 meson compile -C "$OUT/meson-$mode" --verbose
```

Generate each profile in a new directory outside the package directories and
sealed SDK. The profile stores relative paths, so the profile, SDK, project
source and packages can move together before configuration. Configure a new
build directory after moving them. Runtime receipts, headers and libraries
are verified again at build time; a changed package requires regenerating the
profile. The trace shows the normal source/build-local includes followed by
libc++ headers (C++ only), the Dunit musl headers and the selected LLVM resource
headers. Link commands use explicit sysroot startup objects, package
libraries, and native musl. Host link searches and host runtime libraries
are not accepted. The one same-directory build-only RUNPATH requested
by Meson for `link_with` is omitted, never stored in the ELF.

For the guest fixture, put each build's `cpp20_runtime_project` into an
isolated overlay under `app/`, renamed to `cpp20_runtime_<cmake|meson>_<static|dynamic>`.
Put the two dynamic builds' `libdunit_runtime_cmake_bridge.so.1` and
`libdunit_runtime_meson_bridge.so.1` and the qualified shared
`libc++.so.1`, `libc++abi.so.1` and `libunwind.so.1` under `system/lib/`.
Do not copy a host libc or interpreter; the full image supplies the verified
Dunit musl at `/system/lib/ld-musl-x86_64.so.1`.

```sh
python3 tools/test_cpp20_runtime_project_host.py
python3 tools/qemu_test.py --build --image-profile full --accel tcg \
  --qmp-transport stdio --markers-file tools/cpp20_runtime_project_markers.json \
  --initrd-overlay "$OVERLAY"
```

Each app checks mixed C/C++ arguments, native 128-bit quotient and remainder,
heap-backed STL sorting/charconv, a typed exception and exactly one unwind
cleanup. The dynamic case throws from a linked DSO across the PIE boundary.
The manifest checks each app's own result, exit status and VFS cleanup.
The project driver does not qualify unrestricted third-party compiler flags,
modules, general transitive plugin graphs, filesystem/chrono variants, TLS
destructors, C++23, or physical boot.
