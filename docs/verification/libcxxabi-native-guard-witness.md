# Standalone libc++abi guard regression witness

This is the separate acceptance fixture for the narrow libc++abi native
identity adapter. It does not replace the original concurrent integrated
C++20 workload, its markers, or the independent C loader run. No fixture
here is built, packed, installed, or run by default. The corrected V3
static and PIE modes passed on the separately pinned historical
[731-entry software fixture image](cxx-integrated-sdk-evidence.md#standalone-v3-on-the-separate-731-entry-image).

## Host: observe the pending wait, not timing

Use the verified LLVM 23.1.5 source and its pristine
`libcxxabi/src/cxa_guard_impl.h` SHA-256
`a797e74fdd91db19cfe8df5ce8a8a8b5ac1ecc0386fe9675476c786b40d34853`.
Compile `tests/fixtures/cpp20-guard/host_logic.cpp` once as a POSIX host
C++20 executable with `-pthread`, the pinned host Clang/libc++ headers and
their generated `__config_site`, and the verified source includes
`libcxxabi/include`, `libcxxabi/src`, and `libcxx/src`. Do not mix host
objects or these test substitutions into the Dunit runtime. The header's
upstream `TESTING_CXA_GUARD` facility is fixture-local.

The actual upstream global-mutex guard receives fake identities and an
instrumented condition variable. Before entering real `pthread_cond_wait`,
the contender reports the wait hook while still holding the guard mutex.
The owner cannot change pending state until that mutex is atomically
released by the condition wait. The owner then publishes the exact value,
the waiter actually observes it, and the fixture checks one broadcast and
final guard completion. Two isolated host children require SIGABRT before
reaching wait: real same-thread reentry, and the captured raw ENOSYS
`−1`/low-32-bit alias applied to two distinct threads. An unexpected wait,
a return, or a watchdog signal is not a pass. These host cases prove the
algorithm branch and explain the old failure; they do not prove Dunit
TLS or actual native guard execution.

Run the separate synthetic raw-verifier controls:
`python3 tools/test_cpp20_native_guard_oracle_host.py`. They are not native
evidence. The other V2 host source/provenance checks remain required.

## Native: real static and PIE guards

Compile the same `tests/fixtures/cpp20-guard/native.cpp` for both modes with
the existing isolated `tools/sdk/dunit_cxx.py` compile/link flags, adding
`-D_GNU_SOURCE -Werror -DDUNIT_NATIVE_GUARD_PIE=0` for static and changing
the last value to `1` for PIE. No runtime override, interposed API,
early warming, fixture serialization, or raw musl syscall remapping.

- Static uses the ordinary `crt1.o/crti.o/crtn.o` sequence and exact refreshed
  PIC `libc++abi.a`, static libunwind, compiler-rt builtins, and `libc.a`.
  Preserve the link trace selecting `cxa_guard.cpp.o` from the exact adapted
  archive; require ET_EXEC, no PT_INTERP and the ordinary native ELF gate.
- PIE uses `Scrt1.o/crti.o/crtn.o` plus actual `libc++abi.so.1`,
  `libunwind.so.1` and `libc.so` from one matched Dunit closure; use
  `--no-allow-shlib-undefined` and the existing dynamic native ELF gate.
  Verify the executable imports the guard entry points, the actual loaded
  ABI DSO strongly imports `gettid`, the native loader path and exact
  package bytes, and reject RPATH/RUNPATH/TEXTREL. Retain the package,
  link and packed-file SHA-256 receipts; raw serial cannot prove these.
- Add only the two fixture executables under `/app/cpp20_guard_static` and
  `/app/cpp20_guard_pie` to an explicitly selected staged test overlay.
  Use the separately agreed no-smoke SDK Terminal profile and dedicated
  `tools/cpp20_native_guard_markers.json`. Do not change the default image,
  any production policy, or the integrated workload's own gate.

In each real process, both pthread IDs are positive, distinct and match
the existing Dunit `SYS_GET_TID` query, and two live workers converge on
one fresh aligned Itanium guard. The owner holds the pending guard until
the contender announces its approach to the same guard. Exactly one
initialization and two exact reads are required. The native rendezvous
does **not** certify the internal condition wait; only the deterministic
host witness directly observes that path. No timing is inferred.

The ordinary parent spawns an absolute-path child with an empty environment
after both worker joins. The child acquires a different fresh aligned
guard, emits one PID/TID-bound armed event, and calls the ABI again on the
same thread. This is a direct guard ABI test, not recursive C++ source
initialization. The raw verifier requires the original libc++abi diagnostic
and exact same-child `[WAIT] ... kind=6 code=-6`. The current pinned musl
`waitpid` wrapper maps that to `WIFSIGNALED` and `WTERMSIG == SIGABRT`,
which the parent checks before emitting `posix_sig=6` and returning cleanly.
The old integrated multithread failure's raw `kind=0 code=-6` (normal exit
byte 250 in the wrapper) is not valid for this isolated leader. Wrong PID,
normal exit, a different signal, timeout, malformed marker, or a dying
parent is rejected.

The first standalone V2 guest attempt remains a strict negative. Its static
worker IDs 3 and 4 completed one initialization and two reads; the armed
isolated child 5 produced the exact recursion diagnostic and native
`kind=6 code=-6`. The stale normal-exit assertion failed the parent before
PIE could run. Full original raw serial SHA-256:
`4946c6b831243692a7fe1f6ad6c25ce3728c51d971b8f6035b4af4daccf4da3f`.
The 734-entry V2 failure is not counted as evidence for the 731-entry V3 pass.

Verify the full raw serial and original harness result together:
`python3 tools/verify_cpp20_native_guard_guest.py --manifest tools/cpp20_native_guard_markers.json --result harness-result.json --serial qemu-serial.full.log`.
Retain both original historical V3 negative custody and any new failure.
A successful standalone witness would not close integrated P0.2 or any
bare-metal, broad ABI, startup, unload, or performance claim.
