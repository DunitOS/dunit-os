# Integrated current-pin C++20 SDK workload

This opt-in fixture is not a stock profile. The existing core,
static-filesystem, shared-filesystem, TLS, DSO and POSIX qualification
fixtures stay unchanged. The [measured evidence](cxx-integrated-sdk-evidence.md)
reports the named integrated and C loader outcomes independently of the
standalone guard. This workload does not qualify broad P0.2 or P0.3.

## Intended workload

Both installed CMake SDK variants use the SHA-pinned C transaction helpers
and the exact previously qualified filesystem/clock/worker implementation.
Configuration checks and copies those nine files into the private project
build root before passing paths to the installed SDK compiler. The required
source layout is `tests/fixtures/{cpp20-integrated,cpp20-runtime-posix,cpp20-runtime-workload}`
and `userspace/ctests` for the two IPC helpers, under the same relative parent
before and after relocation. The separate historical binaries are not linked,
launched or reused as evidence for this workload.

The parent uses an opaque 16-byte `getrandom` correlation value (not a
cryptographic authenticator, never printed). The sole child starts by proving
it did not inherit the task pipe. It checks kernel attribution of the ready,
FD transfer and `SIGUSR1`, the signal's pending state and `EINTR`, CLOEXEC,
bounded exact frame through EOF and its C++ parsing. Before replying, it runs
the entire runtime transaction. The parent authenticates the reply sender,
checks the exact correlation bytes and sorted values, reads the exact
lifecycle trace through a **separate** private pipe to EOF and reaps that
child normally. No daemon, additional privilege, persistent disk, network,
external process or ambient loader setting is required.

Two real workers check mutex/CV wakeup, the unchanged-value atomic wait and
release, native-bracketed `steady_clock` and `system_clock`, and actual
filesystem create/rename/size/enumerate/read/remove on exclusively owned
volatile files. One worker initializes a nontrivial C++ TLS object in the
library, crosses the executable/library boundary in both exception
round-trips, and must retire TLS once before the coordinator observes `join`.
The two RTTI types are the pinned ABI's `std::runtime_error` and
`std::logic_error`; each direction checks positive and negative downcasts and
exact exception payload. The library rethrows the original exception.

The PIE does not link the versioned plugin. It checks zero mappings of the
exact absolute path, loads `libdunit_sdk_integrated.so.1` with `RTLD_NOW |
RTLD_LOCAL`, verifies the actual defining image with `dladdr`, and confirms
residency after closing the handle without using it again. The static variant
uses the same C++ code as an internal archive, not `dlopen`. The plugin's
loader constructor invokes a C++ object constructor and registers the C++
destructor with process-wide `atexit`; static explicitly constructs only in
the spawned child. This is not compiler-emitted DSO teardown or unloading.

| Trace | Exact witness |
| --- | --- |
| `CUAVRBTJSD` static / `CUAVRBTJXD` PIE | `C` construct; `U` library throw cleanup; `A` executable catch; `V` cleanup for executable-origin throw; `R` library RTTI + rethrow; `B` executable catch; `T` TLS retirement; `J` joined workers and cleaned filesystem; `S` static return or `X` successful close (still resident); `D` normal process destructor before actual EOF. |

## Gates before claiming qualification

1. Start with the exact source patch, installed relocated CMake SDK (including
   bundle verification), LLVM/LLD 23.1.5 and a single current native lineage:
   musl `7492af8fcdc070c546769403091930f7b55add76`, libc.a `5d7b2554…`,
   byte-identical libc.so and loader `88f2a0b6…`, compiler-rt `510e2761…`,
   static FS libc++ `b2291062…`, shared **FS-ON** libc++ `3b3edf91…`, shared
   libc++abi, and libunwind `f409b6bb…`. Use the corrected measured
   [static and shared ABI identities](cxx-integrated-sdk-evidence.md#image-and-tools)
   with their verified receipt/header/CRT inputs. Do not put differing
   `libc++.so.1` providers in the same image, or use digest prefixes in
   this description as trust roots.
2. Generate **new** static and dynamic profiles for this source using
   [the installed CMake project interface](../sdk/cxx-runtime-project.md).
   Export `DUNIT_LLVM_BIN`, configure each with its generated toolchain,
   fresh Ninja build dir and `-DCMAKE_BUILD_TYPE=Release`, and retain actual
   verbose compiler/link traces. Neither target adds a new driver flag.
   Run the synthetic host oracle tests with
   `PYTHONDONTWRITEBYTECODE=1 python3 tools/test_cpp20_integrated_oracle_host.py`.
   Independently verify the nine input copies, cross-device/path relocation,
   source hashes and native output provenance. If installed-driver generation
   rejects a target, stop; do not broaden its allowed flags to make this pass.
3. Independently audit both new executables and the plugin before packing.
   Require the static ET_EXEC with no interpreter or dynamic entries and a
   link map selecting the project archive and true libc++abi TLS wrapper +
   libc hook. Require PIE ET_DYN with `/system/lib/ld-musl-x86_64.so.1`,
   **no** plugin DT_NEEDED or plugin entry import, and plugin ET_DYN with
   exact `libdunit_sdk_integrated.so.1` SONAME, no interpreter, exported
   fixture entry and nonempty PT_TLS. Both dynamic roles require only the
   pinned libc++/libc++abi/libunwind/libc closure, strong shared standard
   typeinfo imports bound to the ABI, no search paths, no TEXTREL, W^X,
   a non-executable stack, EH_FRAME, NOW and RELRO. Require real unwind,
   `__cxa_thread_atexit`/strong provider as appropriate, filesystem/clock/
   worker usages and C imports instead of accepting only a SONAME. Retain the
   exact before-pack SHA of each app, plugin and three runtime DSOs.
4. For this workload the required additions to a no-smoke **Full SDK
   Terminal** image are the two apps under `/app/cpp20_integrated_{static,pie}`,
   the single versioned plugin, and the three matched FS-ON closure DSOs
   under `/system/lib`. The measured 734-entry image also contained the two
   unused standalone V2 test apps; reproduce that exact inventory if
   replaying its evidence. Verify embedded hashes, stock projection, boot
   config and unchanged C loader artifacts. No additional symlink or core
   shared library is staged. For an authorized exclusive slot:

   ```sh
   python3 tools/qemu_test.py --iso "$ISO" --accel tcg --qmp-transport stdio \
     --markers-file tools/cpp20_integrated_markers.json \
     --cmd-timeout 115 --boot-timeout 90 --timeout 335
   ```

   The default 15-second command budget would truncate the declared waits.
   Use a separate boot of the **same ISO** for the unchanged
   `tools/m6_ldso_markers.json`; only that C boot may see the independently
   PID-correlated intentional RELRO fault.
5. Replay the first boot's raw serial and result JSON with
   `python3 tools/verify_cpp20_integrated_guest.py --manifest
   tools/cpp20_integrated_markers.json --result ... --serial ...`. Reject
   empty/coalesced, reordered, duplicate or contradictory scopes, a missing
   foreground load/PID-correlated child wait/parent status/clean VFS, or a
   post-ready fault. The native assertions, not a host reimplementation,
   verify the kernel-attributed token/FD/signal transaction and lifecycle.
   Bind both raw boots to the actual packed ISO (before and after) separately
   from this scope replay. Retain negative results unmodified.

Even an actual successful run would be this named CMake workload and C
regression only: it is not real DSO unloading, unrestricted POSIX, the full
SDK feature set, C++23, current-pin Meson, default SDK/runtime activation,
previous-release compatibility, or bare-metal qualification.
