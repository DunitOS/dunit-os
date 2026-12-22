# Opt-in static libc++ filesystem profile

The default [static libc++ bootstrap](libcxx-bootstrap.md) keeps filesystem
support disabled. Supply `--filesystem` to build a separate static package
with upstream LLVM 23.1.5 filesystem code and matching headers. Use the same
verified LLVM tools, source archive, native Dunit musl sysroot and dependency
packages as for the default profile.

```sh
python3 tools/sdk/runtime/build_libcxx.py \
  --source-archive "$LLVM_SOURCE_ARCHIVE" --llvm-bin "$LLVM_BIN" \
  --sysroot "$DUNIT_SYSROOT" --builtins-package "$BUILTINS_OUTPUT" \
  --unwind-package "$UNWIND_OUTPUT" --cxxabi-package "$CXXABI_OUTPUT" \
  --filesystem --output "$LIBCXX_FILESYSTEM_OUTPUT"
```

The optional profile does not modify or replace the default package. Its
receipt records the selected variant and exact native dependency identities.
The producer verifies that the generated headers and compiled archive match
the selected mode, then links the native smoke from real libc++ filesystem
members and Dunit musl's mkdir, readdir, rename and remove implementations.

The fixture checks lexical path operations, directory creation, file status
and size, directory iteration, rename with preserved data, missing-file
status and cleanup. It claims a new process-specific directory in guest
`/tmp` and will not touch a preexisting directory. The scope is disposable
MemFS data in the full developer test image:

```sh
python3 tools/qemu_test.py --build --image-profile full --accel tcg \
  --markers-file tools/cpp20_libcxx_filesystem_markers.json \
  --initrd-overlay "$LIBCXX_FILESYSTEM_OUTPUT/overlay"
```

This does not qualify symlinks, file permission changes, file times,
recursive removal, or disk-backed filesystem behavior. It does not enable
localization, random-device, wide characters or timezone database support,
and does not change the Dunit kernel ABI or make claims about TLS destructors.
