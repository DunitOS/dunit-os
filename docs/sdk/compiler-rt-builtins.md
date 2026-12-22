# Opt-in compiler-rt builtins

This recipe builds the upstream LLVM 23.1.5 static builtins archive for
`x86_64-unknown-dunit`. It is independent of the installed SDK and does not
change its default C or C++ link inputs. The upstream standalone Generic
profile builds PIC core helpers from the Dunit musl headers and the matching
Clang resource headers. It does not enable emulated TLS, executable-stack
hooks, separate atomic builtins, sanitizers or a shared compiler runtime.
It does not provide libunwind, libc++abi, libc++, exceptions or RTTI.

## Build the archive

Use Python 3.12+, CMake 3.20+, Ninja, a prepared Dunit musl sysroot and the
matching Clang, LLD and LLVM archive tools. Get the Linux x86_64 LLVM binary
distribution and `llvm-project-23.1.5.src.tar.xz` from the official
[LLVM 23.1.5 release](https://github.com/llvm/llvm-project/releases/tag/llvmorg-23.1.5).
Verify the binary distribution using the release verification instructions.
The recipe checks the source archive against its pinned release SHA-256
before extraction; version checks on the tools are not package provenance.

Set `LLVM_BIN` to the verified distribution's `bin` directory and
`SYSROOT` to the prepared sysroot (typically `build/dunit-sysroot` in a
developer checkout or `sysroot` under a standalone SDK). Run from the
repository root, choosing an existing writable parent outside the installed
SDK for the otherwise new package directory. The pinned upstream CMake
compiler probes do not handle spaces or quotes in the build parent,
sysroot or toolchain paths. The recipe rejects those paths and audits the
actual target and PIC flags after configuring:

```sh
python3 tools/sdk/runtime/build_compiler_rt.py \
  --source-archive "$LLVM_SOURCE_ARCHIVE" --sysroot "$SYSROOT" \
  --llvm-bin "$LLVM_BIN" --output "$OUT/compiler-rt"
```

The result contains `libclang_rt.builtins-x86_64.a`, the upstream license
and a build receipt with the source and artifact digests. The upstream recipe
can emit Clang's unused `-nostdinc++` warning for its C/assembly sources.
Do not install the result into a sealed SDK. For consumers that need this
archive, list it explicitly after their application objects in the existing
[SDK `--link-only` step](standalone.md#opt-in-split-c20-builds). This
bootstraps compiler helper symbols without introducing any new dynamic
dependency or exposing a shared compiler runtime.

## Qualify the archive

Run the recipe's host contract checks and produce the application overlay:

```sh
python3 tools/test_cpp20_compiler_rt_host.py
python3 tools/sdk/runtime/prepare_builtins_smoke.py \
  --sysroot "$SYSROOT" --llvm-bin "$LLVM_BIN" \
  --package "$OUT/compiler-rt" --output "$OUT/smoke"
```

The split SDK compiles two real C++20 fixtures. Both objects request the
128-bit quotient and remainder helpers; the link trace must select both
from the supplied archive. The native ELF gates check the static and PIE
outputs. The PIE must use the native musl interpreter with `libc.so` as its
only dynamic dependency, GNU RELRO and no RPATH/RUNPATH. See the saved
`static.log` and `pie.log` for the compiler search, archive selection and
ELF headers.

Boot the full developer image with the overlay to check actual results:

```sh
python3 tools/qemu_test.py --build --image-profile full --accel tcg \
  --markers-file tools/cpp20_compiler_rt_markers.json \
  --initrd-overlay "$OUT/smoke/overlay"
```

The fixture compares results from volatile 128-bit operands against known
quotient and remainder values. The harness checks output, exit status, clean
VFS handles, and no panic or user fault after readiness. This covers the
two selected compiler helpers in the tested native link modes, not the
behavior of every archive member or a complete C++ runtime.
