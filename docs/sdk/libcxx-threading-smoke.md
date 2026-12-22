# Native static libc++ threading smoke

This fixture consumes an existing [static libc++ package](libcxx-bootstrap.md)
and its matching compiler-rt, libunwind and libc++abi dependency receipts. It
does not rebuild LLVM, modify a sysroot, or add a syscall or runtime symbol.
Use the same Dunit musl sysroot and pinned LLVM binaries as for the runtime
packages.

```sh
python3 tools/sdk/runtime/prepare_libcxx_threads.py \
  --sysroot "$DUNIT_SYSROOT" --llvm-bin "$LLVM_BIN" \
  --builtins-package "$BUILTINS_OUTPUT" --unwind-package "$UNWIND_OUTPUT" \
  --cxxabi-package "$CXXABI_OUTPUT" --libcxx-package "$LIBCXX_OUTPUT" \
  --output "$THREAD_SMOKE_OUTPUT"
```

The producer links a native static ELF from the checked-in C++20 fixture
and verifies the actual libc++ thread, condition-variable and atomic objects
and Dunit musl pthread entry points in the linker trace. It also checks for
a single initialized `PT_TLS` segment.

The fixture starts two `std::thread` workers. A condition variable publishes
work to both and verifies a timed wait without a state change. An
`std::atomic` wait must not return after a notification alone, and must
observe the payload after the releasing store and notification. Both
workers join; the main thread and both workers must have distinct, correctly
initialized TLS storage, with no cross-thread changes to their values.

```sh
python3 tools/qemu_test.py --build --image-profile full --accel tcg \
  --markers-file tools/cpp20_libcxx_threads_markers.json \
  --initrd-overlay "$THREAD_SMOKE_OUTPUT/overlay"
```

This checks standard-library behavior, not a Linux futex or an optimized
address-wait backend. LLVM's generic atomic wait currently uses timed backoff
on the native Dunit target. The test only covers primitive, trivially
destructible TLS. A nontrivial `thread_local` object currently fails to link:
the pinned libc++abi source only builds `__cxa_thread_atexit` for targets on
its existing platform allowlist, and the native Dunit archive does not export
it. TLS destructor registration, shared-runtime TLS, and wider contention
and timing behavior remain unqualified.
