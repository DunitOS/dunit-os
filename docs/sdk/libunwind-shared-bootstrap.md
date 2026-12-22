# Shared LLVM libunwind bootstrap

This opt-in lane uses the same pinned upstream source and prepared Dunit
musl sysroot as the [static recipe](libunwind-bootstrap.md). It builds
upstream's native PIC object target and links `libunwind.so.1` with the
Dunit SDK's ELF settings. It does not change the default SDK, install
anything into a sysroot, or qualify C++ exceptions, libunwind's complete
shared ABI, or shared libc++abi and libc++.

From the Dunit OS source checkout:

```sh
python3 tools/sdk/runtime/build_shared_libunwind.py \
  --source-archive "$LLVM_SOURCE_ARCHIVE" --llvm-bin "$LLVM_BIN" \
  --sysroot "$DUNIT_SYSROOT" --output "$SHARED_UNWIND_OUTPUT"
```

The sysroot must include its native musl loader and an identical link-time
`libc.so`. The output is a new directory containing headers, the upstream
license, `lib/libunwind.so.1`, a build receipt, and an isolated QEMU overlay.
The producer verifies the SHA-pinned LLVM source, native PIC build commands,
target ELF types, exact interpreter, SONAMEs and needed libraries, RELRO,
immediate binding, and one mapped unwind index in each ELF. It rejects
embedded runtime/library search paths and text relocations. The smoke's
bridge DSO has no library dependencies; `libunwind.so.1` needs only
`libc.so`. Both DSOs in the overlay are under `system/lib/`, not on the
host's library path.

The PIE uses native musl's `dl_iterate_phdr` to check three independent
mappings with `PT_GNU_EH_FRAME`: its own code, the bridge DSO, and shared
libunwind. The bridge calls back into the PIE without a frame pointer,
and LLVM's `_Unwind_Backtrace` must observe three exact return PCs in
order across that bridge. Also check that writable state in the bridge
has the expected value before and after the call.

Run the fixture with the full developer test image:

```sh
python3 tools/qemu_test.py --build --image-profile full --accel tcg \
  --markers-file tools/cpp20_unwind_shared_markers.json \
  --initrd-overlay "$SHARED_UNWIND_OUTPUT/overlay"
```

Keep the static unwind, existing loader and ABI regressions alongside
this smoke. Cross-DSO exception propagation, unload/registration, and
threaded and signal-frame unwinding are separate qualification work.
