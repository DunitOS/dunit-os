# Static libc++abi experiment

This is a separate, opt-in build of the LLVM 23.1.5 Itanium C++ ABI
implementation against Dunit musl. The output is useful for testing static
exception dispatch. It does not change installed SDK files, select an
exception runtime for ordinary applications or enable exceptions in the
existing bootstrap compiler front end.

## Build and link

Use the official LLVM 23.1.5 source archive and host tools, Python 3.12+,
CMake, Ninja, GNU `readelf`, and the same prepared musl sysroot as the static
libunwind package. First build the [compiler-rt builtins package](compiler-rt-builtins.md)
and the separate Dunit libunwind package.

From the repository root, set `LLVM_BIN`, `LLVM_SOURCE_ARCHIVE`, `SYSROOT`,
`LIBUNWIND_PACKAGE`, and `BUILTINS_PACKAGE` to those inputs. Choose an existing
parent directory outside all packages and the SDK for the otherwise new
output directory. Use paths without spaces or quotes for the build parent,
toolchain and sysroot.

```sh
python3 tools/test_cpp20_libcxxabi_host.py
python3 tools/sdk/runtime/build_libcxxabi.py \
  --source-archive "$LLVM_SOURCE_ARCHIVE" --sysroot "$SYSROOT" \
  --llvm-bin "$LLVM_BIN" --libunwind-package "$LIBUNWIND_PACKAGE" \
  --builtins-package "$BUILTINS_PACKAGE" --output "$OUT/libcxxabi"
```

The upstream runtimes CMake build supplies its generated libc++ headers and
target prerequisites to build `cxxabi_static`. Its Linux CMake platform
selects the POSIX build configuration only: compiler commands are audited
for `x86_64-unknown-dunit`, Dunit headers and PIC. Dunit libc provides the
pthread and dl symbols; there are no separate dependencies on those libraries.
Availability of the platform-level thread exit hook is checked against the
actual native libc archive instead of relying on the static compile probe.

Only the `libc++abi.a` archive and its two upstream headers are packaged;
the built-in unwind dependency and libc++ headers are not installed. The
native static smoke is linked against the separately verified libunwind
package and the declared builtins archive, not the CMake build's in-tree
unwinder or a host runtime. `build.json` pins the inputs and `smoke-link.log`
records selection of the exception implementation and LLVM unwind routines,
and the resulting ELF headers including `PT_GNU_EH_FRAME`.

## Guest check

```sh
python3 tools/qemu_test.py --build --image-profile full --accel tcg \
  --markers-file tools/cpp20_libcxxabi_markers.json \
  --initrd-overlay "$OUT/libcxxabi/overlay"
```

The program throws across two application translation units, catches and
rethrows, then checks the identity of the exception and both stack cleanup
callbacks. The marker requires exit 0 and clean VFS handles and rejects
unexpected user faults and panics. This does not qualify shared libraries,
cross-DSO exceptions, TLS destructor lifetime, unwinding on other targets,
or libc++.
