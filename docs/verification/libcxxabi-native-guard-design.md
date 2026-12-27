# Dunit libc++abi local-static guard identity (candidate)

The separate integrated C++/POSIX V3 fixture remains concurrent and unchanged.
The first 732-entry image ran static successfully, then failed in PIE, and
its C loader follow-up did not run. The [measured evidence](cxx-integrated-sdk-evidence.md)
records the corrected integrated run and separate C control on 734, plus
the standalone V3 verification on a different 731-entry image.
These are narrow gates, not broad P0.2/P0.3.

## Observed failure and selected repair

On the exact V3 image `73041c09804504400aaa9d0c13ef12306527833d94acfdb22becfc79f1e06ede`,
PIE worker PID 7 created distinct native TIDs 8 and 9. Two `invalid syscall
number: 1145307301` diagnostics follow those thread-ready records, then the
real `__cxa_guard_acquire detected recursive initialization` abort. The same
child was reaped with native `WAIT kind=0 code=-6`, and the ordinary fixture
parent failed the transaction. Raw serial SHA-256
`143951378244573c2872b91333b92612a55f23b5602395f52861b730b845cdc0`.
The static `CUAVRBTJSD` result and this dynamic negative are both retained.

In LLVM 23.1.5 the guard's generic pthread path uses raw `syscall(SYS_gettid)`.
The actual old `libc++abi.so.1` stores and compares the return of that exact
call. Dunit musl defines this Linux-style number as an unsupported sentinel
`0x444400a5`; the kernel returns ENOSYS and musl converts it to −1, so a
pending guard's owner and its concurrent newcomer falsely look identical.
The linked libc++ thread-local-data singleton is a candidate call site, not
a native guard-address attribution. The defect is in the recorded identity,
not a reason to serialize the workload or remove recursive-init detection.

The producer makes one pinned-header transformation inside its fresh private
LLVM extraction. The static producer selects only the verified `7492af8`
libc.a; it still works with a static-only sysroot. The shared producer also
requires the corresponding exact current libc.so and byte-identical loader.
The adapter calls the existing strong
`::gettid()` and explicitly aborts for a nonpositive ID, leaving the guard
layout, locking, waiting, publication and abort/retry algorithms unchanged.
The installed musl already declares `pid_t gettid(void)` under GNU feature
visibility; this recipe already uses `-D_GNU_SOURCE`, verified for the guard
compile. Main and pthread IDs come from their existing native initialized
TCB. The static guard object must import the strong libc API, not raw
`syscall`; shared libc++abi uses that same PIC object and must expose the same
SONAME/dependencies and strongly import `gettid` from the exact libc provider.
Both package receipts bind the symbol strategy and before/after source hashes
alongside existing archive/target/loader fingerprints. An old current-pin
static ABI receipt is not a valid new shared producer input.

### Static-only adapted musl candidate

The exact independently rebuilt `3e98ba4e` musl archive
`f183d7fbd4167e97367371052d25b981a6a42ed90935dd73ff5d8c8ce6297bbc`
is an additional static-only input. The original verified `7492af8` archive
pin remains intact. Fresh old/new source builds on the same host yielded
1354/1355 identical ordered archive members; only `fdatasync.lo` differs.
The candidate's real positive ordinary fixture is
`tests/fixtures/cpp20-guard/native_concurrent_static.cpp`: compiler-generated
language-level local static construction, two distinct positive native
thread IDs, constructor held pending until both normal attempts, one
initialization, both readers get the exact payload. The expected native
markers also retain the unchanged ordinary STL/exception and disposable
filesystem regression commands. The old unadapted candidate's same ordinary
fixture returned -6 after a false recursive-initialization diagnostic; the
adapted static candidate passes on the same historical QEMU kernel without
raw gettid ENOSYS. This does not trace the internal guard wait or qualify
PIE/DSO, shared runtime, physical hardware, Qt, or a stock SDK release.
The shared producer deliberately refuses this new static-only parent; the
original exact historical shared libc/loader-pair check is unchanged.

This does not make raw musl `SYS_gettid` work. Mapping it to existing Dunit
`SYS_GET_TID=32` would need a separate musl fork pin and regression review of
raw callers (including musl `synccall`); it is not part of this adapter. No
kernel, syscall, exported libc API, authority or SDK driver changes.

## Required acceptance before claiming a repair

1. Run `python3 tools/test_cpp20_libcxxabi_guard_host.py` plus the existing
   static/shared libc++abi producer and TLS checks. The new host tests reject
   wrong/duplicate upstream source, incorrect after hash, incomplete/escaped
   runtime family, weak or raw imports and stale parent receipts. For guard
   behavior use the pinned upstream mockable global-mutex guard: hold the
   initializer, observe a distinct fake TID entering its condition wait,
   release, require one initialization and exact observed value; a separately
   armed same-TID reentry must take the original diagnostic abort. Check the
   old captured −1 alias as a negative control where practical. None of these
   mock results is a native witness.
2. Rebuild static ABI and its shared descendant from the same official
   LLVM 23.1.5 source and exact musl. Rebuild static/shared FS libc++ with
   the approved producers against the new ABI package identities, not merely
   hand-edited receipts. Unchanged musl, builtins and libunwind may be reused
   only by their actual existing hashes/receipts. Retain the actual guard
   object `U gettid`, libc strong `T gettid`, shared strong undefined/export
   cross-checks, original TLS forwarding, unchanged public exports, SONAME,
   NEEDED, native loader, NOW/RELRO/W^X and source/link traces.
3. Native controlled guard fixture candidates, static and PIE/DSO: in an
   ordinary child, two real pthreads rendezvous before competing for the
   same fresh guard word. Compare their positive IDs from `gettid()` with
   the existing native `SYS_GET_TID` and require that both were live and
   distinct. Hold the initializer open until both attempts have been issued;
   require no early completion, exactly one initializer, both readers seeing
   the same known value, and zero exit with clean VFS. Use the actual guard
   entry points on an aligned owning fixture word for the negative separately:
   one child acquires it, emits a single `armed` phase record, and reenters it
   on the same thread. Require the exact recursion diagnostic and that same
   child's ABRT status, not a timeout or earlier initialization error. The
   isolated leader's raw status is `kind=6 code=-6`, decoded by the pinned
   `waitpid` as `WIFSIGNALED` with `WTERMSIG == SIGABRT`. The historical
   integrated multithread failure's `kind=0 code=-6` is a different status
   and is not accepted for this fixture. Prove the parent recognizes the
   intended child and survives with clean VFS. Do not infer
   the internal wait from timing alone; the deterministic host wait witness
   and retained real V3 contention failure are separate evidence.
4. Re-link the original integrated V3 source, with markers unchanged and a
   single matched FS-ON package chain. Check the actual embedded bytes and run
   both strict C++ commands; independently run the unchanged C loader suite
   on the same image. Retain the first failed V3 boot and PID-correlated
   outputs. No fallback library, target flag, early initialization or
   fixture serialization may hide this bug. No genuine unload or broad
   toolchain coverage is inferred from this specific repair.
