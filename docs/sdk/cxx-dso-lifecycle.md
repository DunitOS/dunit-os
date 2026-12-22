# Native C++ DSO lifecycle smoke

This opt-in fixture uses the existing Dunit musl loader and explicitly supplied
shared [libunwind](libunwind-shared-bootstrap.md) and libc++abi packages. Build
both with the same pinned LLVM 23.1.5 tools and native musl sysroot. The preparer
checks their SONAMEs, dependency lists and build receipts, including the exact
unwind library used by the libc++abi producer.

```sh
python3 tools/sdk/runtime/prepare_cxx_dso_lifecycle.py \
  --sysroot "$DUNIT_SYSROOT" --llvm-bin "$LLVM_BIN" \
  --libunwind-package "$SHARED_UNWIND_OUTPUT" \
  --libcxxabi-shared-package "$SHARED_CXXABI_OUTPUT" \
  --output "$LIFECYCLE_OUTPUT"
```

The new output directory contains an isolated overlay, a receipt with SHA-256
digests, and the upstream notices. The PIE depends only on musl, not the plugin.
The plugin has one exported C entry point and explicit shared libc++abi,
libunwind and musl dependencies. The ELF gates check the native interpreter,
W^X, RELRO, immediate binding and the absence of embedded library search paths
or text relocations. The plugin also requires real `__dynamic_cast`,
`_Unwind_Backtrace` and `atexit` imports.

```sh
python3 tools/qemu_test.py --build --image-profile full --accel tcg \
  --markers-file tools/cpp20_dso_lifecycle_markers.json \
  --initrd-overlay "$LIFECYCLE_OUTPUT/overlay"
```

The PIE starts two fresh children, each doing two `dlopen` / `dlsym` /
`dlclose` cycles. Each call checks a successful and a failed RTTI downcast
inside the plugin, a real plugin frame reported by LLVM's unwinder, cumulative
plugin state, and an automatic object's destructor. A parent pipe must show
exactly `CrxrxD` before EOF for each child: one global constructor (`C`),
an automatic destructor (`r`) and a successful close (`x`) for each call,
then one global destructor (`D`) on ordinary process exit. Both children
must exit zero; the guest harness also checks VFS handles.

**Close is not unload:** the pinned Dunit musl implementation keeps a
`dlopen`ed DSO mapped until process exit. The fixture checks that the original
mapping remains after each close without using a closed handle or the old
function pointer. It compiles the C++ global teardown with
`-fno-use-cxa-atexit` to use musl's normal process-wide `atexit`; it does not
test unloading, a destructor at `dlclose`, mixed-DSO RTTI, exceptions, TLS
destructors, or deployment as a full C++ runtime. The static SDK default and
loader/ABI contracts remain unchanged.
