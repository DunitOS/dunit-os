# Native static libc++ chrono smoke

This fixture consumes the existing [static libc++ package](libcxx-bootstrap.md)
and the exact compiler-rt, libunwind and libc++abi dependency receipts. It does
not rebuild LLVM, modify the prepared Dunit musl sysroot, or change SDK defaults.
The builder verifies the native libc++ clock configuration, checks that the
linker selects libc++'s `chrono.cpp` and musl's clock and sleep objects, and
applies the native static ELF gates.

```sh
python3 tools/sdk/runtime/prepare_libcxx_chrono.py \
  --sysroot "$DUNIT_SYSROOT" --llvm-bin "$LLVM_BIN" \
  --builtins-package "$BUILTINS_OUTPUT" --unwind-package "$UNWIND_OUTPUT" \
  --cxxabi-package "$CXXABI_OUTPUT" --libcxx-package "$LIBCXX_OUTPUT" \
  --output "$CHRONO_SMOKE_OUTPUT"
```

The program brackets `system_clock::now()` and `steady_clock::now()` between
direct reads of the corresponding native POSIX clocks. It repeats after a
20 ms monotonic sleep and requires the elapsed steady interval to cover the
requested sleep. The comparisons use each C++ clock's duration precision.
A separate runtime check verifies the 2000 leap day and weekday, rejects
February 29, 1900, and round-trips Unix time −1 to December 31, 1969 at
23:59:59.

```sh
python3 tools/qemu_test.py --build --image-profile full --accel tcg \
  --markers-file tools/cpp20_libcxx_chrono_markers.json \
  --initrd-overlay "$CHRONO_SMOKE_OUTPUT/overlay"
```

Use a guest boot with working `CLOCK_REALTIME`; the test compares to the
guest's own clock, not the host wall time. It does not qualify hardware clock
accuracy, a timing budget, time zones, tzdb, locale-dependent formatting or
C++ UTC/leap-second clocks.
