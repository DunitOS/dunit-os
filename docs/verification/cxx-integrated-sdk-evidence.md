# Integrated C++20 SDK and C loader: measured software evidence

Three independent QEMU TCG boots passed: the named installed-CMake static
and PIE workload and the unchanged original C M6 loader regression on
one image, then the standalone V3 guard on a separate image. This is
software evidence for specific fixtures, not a qualification of a
current stock image, an SDK release, full P0.2/P0.3/M6, KVM, or physical
hardware.

## Image and tools

Both boots used the same historical no-smoke Full SDK Terminal contents
from stock source `88f1fcc0f7bcd0bcb8394a68e833b8a85aad4716`, plus eight
exact fixture/runtime entries. The actual packed 734-entry ISO stayed
byte-identical through both boots (SHA-256
`7b4f80f92f10fa80ed3eef0412972e3e9b428422bb58b1d16fb345681e4c3b87`).
None of the 726 historical stock entries changed, including the original
four C loader files and matching musl runtime/loader. This is not a
rebuild from the current queue. The two embedded standalone executables
in that image were V2 and were not part of either passing command set.

The adapted libc++abi producer and dependent libc++ filesystem-enabled
packages used LLVM/LLD 23.1.5 and native musl
`7492af8fcdc070c546769403091930f7b55add76`. The private adapter leaves the
guard algorithm intact and uses the existing strong libc `gettid` API;
it does not change raw syscall mapping. The independent checks recorded:

| Measured runtime input | SHA-256 |
| --- | --- |
| Adapted static libc++abi | `a889143a74082f18d566e179b2a0cc4b540550b4418a9b096012361f06c93e2f` |
| Adapted shared libc++abi | `f3ad69458daf22cdf06366b31a94a76587d4c80d06a9f76b46cf0a849be17fb7` |
| FS-enabled shared libc++ | `3b3edf91b15e2ea67a83c746a3d4fc66ac1a26a139edbdb5fdf095e9fd4a76a7` |
| Shared libunwind | `f409b6bb9add527c2435b3440eee1d2e56255624817c198f559339cf947d5248` |

The original runtime producer supervisor returned nonzero during
temporary-file cleanup inventory. It was not a clean end-to-end command
result. The finalized canonical packages, their receipt identities and
six native ELF file checks were independently validated afterward. The
later fresh installed-CMake relink and actual guest results are separate.

## Passing 734-entry runs

1. **Integrated C++20.** The original manifest, concurrent fixture V3 and
   strict raw oracle were unchanged. Static produced `CUAVRBTJSD` and
   PIE produced `CUAVRBTJXD`. Each worker pair was distinct and joined,
   the child and foreground parent exited zero, and separate VFS-clean
   records followed. The workload checked real exception/RTTI/TLS and
   thread/atomic behavior, private filesystem and clock operations,
   native-attributed fd/signal/IPC, and the original dlopen lifecycle.
   In particular the plugin remained resident after handle close; this
   does not verify actual DSO unload.
2. **Original C M6 control.** The unchanged loader manifest ran in a
   fresh boot of the same ISO. Exactly one deliberate RELRO write fault
   for child PID 7 was followed by the same child `WAIT kind=1 code=-14`.
   The original parent completed the loader checks and exited zero, with
   VFS clean and no unrelated fault. This does not establish compatibility
   with a previously published dynamic ELF.

## Standalone V3 on the separate 731-entry image

The separate no-smoke image comprised the same 726 historical #31 stock
entries plus only two corrected guard apps and three matched runtime
providers. The integrated static and PIE apps and their plugin were
absent. The exact ISO SHA-256 stayed unchanged:
`b683b14aacc71443d5842502a89d16dee28aa0da8c26185a3d1a3761bf4816c6`
(349,882,368 bytes). The single BIOS/Q35 QEMU TCG guest used four
presented vCPUs and QMP stdio. The original standalone marker contract
and the versioned V3 raw oracle both passed.

| Mode | Parent | Workers | Isolated recursion child | Result |
| --- | --- | --- | --- | --- |
| Static | 2 | 3, 4 | 5 | One initializer, two readers, `5971e3ac`, same-child native wait `kind=6 code=-6` and POSIX `SIGABRT`. |
| PIE | 6 | 7, 8 | 9 | One initializer, two readers, `5971e3ac`, same-child native wait `kind=6 code=-6` and POSIX `SIGABRT`. |

Both parents survived, exited zero and left clean VFS handles. The
recursion messages and same-child signal statuses belong only to the
deliberate isolated negatives. The two-worker rendezvous does not
measure the internal condition wait or prove performance. This test
does not add raw musl `SYS_gettid` support.

Before this run, six synthetic raw-oracle tests and fresh static/PIE
ELF and link checks also passed. Those host outcomes are separate
from the actual guest. The standalone run did not rerun the integrated
commands or the C loader suite on this 731-entry image.

## Earlier failures

- **Original 732-entry integrated image: strict failure.** Static passed,
  then the PIE's two distinct workers encountered the recursive guard
  diagnostic. Child 7 reported `kind=0 code=-6`, the parent failed, and
  the separate C loader command was not run on this image. This is not
  the 734-entry corrected run.
- **Initial standalone V2 on 734: strict failure.** The static worker
  pair completed one initialization and two reads; the armed isolated
  child 5 produced the exact recursion diagnostic and native
  `kind=6 code=-6`. The obsolete normal-exit assertion rejected that
  status; the parent exited 1, VFS was clean, and PIE never ran. This
  remains a failed gate, not a replayed pass.

## Raw bindings

| Outcome | SHA-256 of retained raw archive |
| --- | --- |
| 734 corrected integrated strict pass | `354dd30e4d300afe713cc84c81a3bc7ffbd74def532e3853fa9b1dff8c5e6148` |
| 734 original C M6 strict pass | `c0945c4e5174f3aa6675bb22f671ccbc50d331d392f6983432505680b8ceb50d` |
| 732 original integrated strict failure | `9fa4fa1d8f8c3eb53d6b5132e90802f1bf5c02ae271fbecf46ee7e8f5147dbf5` |
| 734 initial standalone V2 strict failure | `0d16d93f1acadea2b229809e4346201a7d7256248f8094fb148a391111a0fb58` |
| 731 corrected standalone V3 strict pass | `f6265f07fce230e8248e8a1fa681fa0eedc1e5549558bdacc1fa7419a61c47ef` |
| Standalone V3 compile/link/ELF receipts only | `7eb73639d1a8205dafd3c692ce26ac327573fd2d2d14b4b8a560b2f49922aebd` |

Standalone 731 exact full serial SHA-256:
`01c271cfc81b60ecd9087ebcc10586156b3a5663cfd1cc9ab988f070723c61c4`.
Harness JSON: `9baa29c9e6a9aaba2f2555a549b4ae2870019d1cf0f090954b7107fe360efe53`.
Strict oracle JSON: `e8df81acb9dfa0978cc7707c53774dd40499786c5c72616b85651fc0bc4f0f6e`.

See the [workload contract](cxx-integrated-sdk.md), [guard adapter
design](libcxxabi-native-guard-design.md) and [standalone regression
contract](libcxxabi-native-guard-witness.md) for reproduction. A different
image, ABI provider, app pair or loader result needs its own pinned run.
