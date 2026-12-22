# Native C++ thread-local destructor qualification

This developer qualification uses the Dunit musl fork's strong
`__cxa_thread_atexit_impl`, through the pinned libc++abi forwarding entry.
It requires newly prepared native libc, its byte-identical loader, and runtime
packages whose receipts match that sysroot. The old pin does not qualify.
The normal C driver, default bootstrap profile, loader name and ELF gate
are unchanged. A package without that exact strong provider does not
gain the wrapper.

## Lifecycle covered

The fixture uses real nontrivial C++ `thread_local` objects both linked
statically and defined in a resident DSO needed by a native PIE. It spawns
exact children and checks their byte-for-byte traces and wait status:

- Main returns or calls `exit(23)`: TLS drains LIFO before ordinary exit
  handlers, including global/static registrations before and after the
  first TLS object. The initial thread as sole pthread also exits via
  `pthread_exit`: early TLS, iterative POSIX key callbacks, newly registered
  TLS and then globals; the process-exit drain cannot duplicate TLS callbacks.
- An ordinary worker returns; another explicitly calls `pthread_exit`.
  Both drain LIFO, including a TLS destructor which initializes another
  nontrivial TLS object. Existing POSIX key iteration is exercised by
  re-installing the key; additional TLS first touched in the key callback
  drains after the key phase. A separate worker tests
  `std::notify_all_at_thread_exit` after ordinary C++ TLS teardown.
- `_Exit(37)`, `quick_exit(38)` and `abort()` do not run ordinary TLS or
  process-exit handlers. Each abnormal child records a byte immediately
  before the intended action; the quick-exit callback additionally runs
  only in its own case. The abort child must report SIGABRT, not a hardware
  fault or an earlier abort during initialization.
- Native `pthread_cancel` and asynchronous cancel selection still return
  `ENOTSUP` without cancelling a live worker or modifying its state.

Non-goals: no real DSO unloading or general pthread process-exit semantics.
The Dunit leader's kernel exit cancels its siblings; the sole-pthread case
does not claim that a secondary can outlive that leader. TLS first initialized
after normal global teardown starts is not retired by this hook. The second
worker drain does not restart the POSIX key phase or impose an ordering between
arbitrary keys; in particular a late key callback cannot be ordered before a
notify hook that has already dispatched.

## Building and gating exact artifacts

Use an isolated checkout and the SDK's pinned LLVM 23.1.5 tools/source.
Record the OS source, actual fork source (published commit or base plus
candidate patch digest), target sysroot files and artifact SHA-256 values.
Rebuild native musl first with the OS baseline compiler ISA wrapper and default
native sysroot preparation path. Rebuild the static unwind/ABI/libc++ and
shared unwind/ABI/libc++ packages against the exact new sysroot using their
existing `tools/sdk/runtime/build_*.py` recipes. Reuse an existing verified
compiler-rt builtins package only if its pinned receipt still verifies.

```sh
python3 tools/sdk/runtime/prepare_native_tls.py \
  --sysroot "$sysroot" --llvm-bin "$llvm_bin" --builtins-package "$builtins" \
  --unwind-package "$unwind" --cxxabi-package "$abi" --libcxx-package "$libcxx" \
  --shared-unwind-package "$shared_unwind" --shared-abi-package "$shared_abi" \
  --shared-cxx-package "$shared_libcxx" --output "$tls_test"
```

The generated overlay contains two executables, the resident TLS fixture DSO,
the three target runtime DSOs, and exactly the tested `libc.so` and loader.
Its build receipt and logs distinguish static archive-member selection from
the strong dynamic relocations, PT_TLS and native interpreter. Validate the
actual embedded bytes against the overlay and check the Full image's
unmodified C fixtures and their ELF contracts before booting.

Run the developer Full Terminal image through `tools/qemu_test.py` with
`tools/cpp20_native_tls_markers.json`. On the same exact ISO and loader,
keep separate boots for the existing C loader (`m6_ldso_markers.json`),
threads (`m6_musl_thread_markers.json`), profile
(`m6_profile_markers.json`) and signals (`m6_signal_markers.json`) contracts.
Keep their original required/forbidden budgets and inspect real command
statuses and VFS cleanup. The expected, isolated C RELRO failure is not part
of the C++ fixture's fault budget. Neither host tests nor linking an ELF
qualifies a runtime result. This is not previous-release or physical hardware
qualification.

## Recorded native qualification

On 2026-12-22, the Full Terminal developer image built from OS
`eedb7c9198e5531dbda0444e3929d3c237a06b01` ran the strict TLS gate with
QEMU TCG (1 vCPU, BIOS). The overlay used the tested musl source tree
`16768de04c5ba269cc63a0b8f201f6324ed25e48` over fork base
`da0463d673b32860c2b7020f343c6e26d4d250a7`, subsequently published as
[dunit-musl `7492af8`](https://github.com/DunitOS/dunit-musl/commit/7492af8fcdc070c546769403091930f7b55add76).
The two corrected fixtures linked with LLVM 23.1.5. This records the
actual guest and artifacts, not a boot of a later release or commit.

| Artifact | SHA-256 |
| --- | --- |
| Corrected Full Terminal ISO | `ba965f1e5de20af3eab05ec709895f5b10ac270b69c1e7c65f4cae2e2f54354a` |
| Static TLS fixture | `fdb05aba52637f509fb0e463dc85a30cbb17e334add6ca40b05469124064af8c` |
| PIE TLS fixture | `b5cfe9192f25495404421baacf8dac8700152e761da9d293f3ca7263ae1673f0` |
| Resident TLS fixture DSO | `2cb637a6c097e099d7a0879ac4cbc087a52bc0e5eeefd2a5fb5685c880f37194` |
| Candidate `libc.so` and interpreter (identical bytes) | `88f2a0b6834a7ef3edf0d6b604d080e99c0db62befd85d657bd4781bb5b71163` |
| Strict TLS marker contract | `d770f5e1f321a551ba0eff1741f56a8b052e14a718cde245c6cbad0e032f9698` |

Both parent commands verified all seven child cases, exited with status 0
and left clean VFS handles. The contract reported no missing or forbidden
markers. The static ELF selected the pinned libc++abi wrapper and native
libc provider; the PIE/DSO gates checked the native interpreter, exact
SONAME/dependencies and RELRO. The resident DSO has nonempty `PT_TLS`, and
the shared libc++abi wrapper imports the real strong libc hook. The native
libc dynamic export comparison showed exactly one addition:
`__cxa_thread_atexit_impl`. The rebuilt pure C static controls did not
link the new registry.

The first Full image (SHA-256
`a49d7b451a1a0073a5badaf0007b89b439595cc58d629f17342d3007756f349b`)
failed the static fixture with status 93 before observing any child
teardown. Terminal supplies a basename in `argv[0]`; the fixture was
passing it to literal-path `posix_spawn` instead of the absolute fixture
path. The correction passes the mode's absolute path and reports distinct
spawn, close and invalid-PID failures. The seven cases, expected statuses
and strict markers were not relaxed. Only the two fixture executables
changed in the corrected image: 731 of 733 root-archive files, the boot
kernel and config, and the native runtime and C controls matched the first
image byte for byte.

The four separate C loader, pthread, profile and signal boots **ran on the
first image** with the candidate libc and passed their original gates.
Their exact tested payloads and loader are unchanged in the corrected
image; they were not rerun there as part of this receipt. These checks do
not combine the complete SDK integration workload with the C loader
regression, qualify a previous release, or establish physical support.

## Publication and rollback

Publish the tested fork commit first; verify the exact commit is reachable
from its upstream branch before changing the OS gitlink. Re-run the SDK
provenance and native image checks on the final source and gitlink, and
publish the OS adapter, fixture and verified gitlink together in a separate
OS commit. Invalidate generated libc/sysroot and runtime package caches
rather than mixing pins. To roll back, revert the OS
pin and capability/fixture patch as a pair, regenerate the sysroot and
runtime packages from the previous pin, and re-run the stock C loader and
native ABI gates. Do not rewrite or force-push either repository.
