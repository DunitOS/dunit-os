# Shared libc++abi experiment

Build a native `libc++abi.so.1` for the opt-in Dunit C++ runtime, and qualify
exception dispatch between a PIE and a DSO. This reuses the audited PIC
`libc++abi.a` objects from the [static LLVM build](libcxxabi-static.md), not a
prebuilt Linux runtime or a second compilation of LLVM. The versioned
library is linked explicitly against the matching native `libunwind.so.1`
and Dunit musl. This does not change the default SDK, install any runtime
globally or qualify the entire shared C++ standard library.

## Build the shared library and fixture

Use Python 3.12+, GNU `readelf`, the pinned LLVM toolchain and a prepared
Dunit musl sysroot. Produce the audited static libc++abi and compiler-rt
packages and the native shared libunwind package first. Both runtime packages
must have been built from the same LLVM source pin and the same Dunit sysroot
for their respective link modes.

Run from the repository root with `SYSROOT`, `LLVM_BIN`, `LIBCXXABI_PACKAGE`,
`LIBUNWIND_PACKAGE`, and `BUILTINS_PACKAGE` set to those inputs. Choose an
existing writable parent outside the installed SDK and runtime packages:

```sh
python3 tools/test_cpp20_libcxxabi_shared_host.py
python3 tools/sdk/runtime/build_libcxxabi_shared.py \
  --sysroot "$SYSROOT" --llvm-bin "$LLVM_BIN" \
  --libcxxabi-package "$LIBCXXABI_PACKAGE" \
  --libunwind-package "$LIBUNWIND_PACKAGE" \
  --builtins-package "$BUILTINS_PACKAGE" --output "$OUT/libcxxabi-shared"
```

The result contains `lib/libc++abi.so.1`, upstream license, dependency and
output SHA-256 receipts, compile/link traces, and a disposable QEMU overlay.
The exact shared unwinder is copied into that overlay alongside the ABI and
test bridge libraries; Dunit's full image still supplies its own musl
interpreter and libc. All linked ELFs must pass the native ELF gate, with
exact declared SONAME and `DT_NEEDED`, GNU RELRO, eager relocation, GNU unwind
headers and no text relocations or runtime library search override. The PIE
uses only `/system/lib/ld-musl-x86_64.so.1` as its interpreter.

## Run the native exception test

```sh
python3 tools/qemu_test.py --build --image-profile full --accel tcg \
  --markers-file tools/cpp20_libcxxabi_shared_markers.json \
  --initrd-overlay "$OUT/libcxxabi-shared/overlay"
```

The test DSO owns canonical RTTI and calls a callback in the PIE. That
callback throws a typed exception. The DSO catches it as its base class,
checks the dynamic type and the executable's cleanup, then rethrows.
The PIE catches the same typed exception and verifies the DSO's cleanup
and its per-boundary catch count. Exit status, VFS handle cleanup and no
unexpected fault are required. This is a startup-linked DSO test, not
`dlopen` exception lifetime, RTTI across separately packaged applications,
TLS destruction, a standalone shared SDK or the full P0.2 integration suite.
