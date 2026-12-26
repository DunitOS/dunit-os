# Direction flag at kernel entry

The live x86 direction flag (DF) must be clear before entering Rust/C. The
interrupted context's saved DF must remain unchanged.

## Memory corruption mechanism

This is reachable from ordinary application code. The compiler-builtins
`memmove` linked into `gui_client` sets DF for an overlapping backwards copy
and clears it before returning. Configuration parsing uses that path when
inserting TOML values into a BTree. A timer can arrive inside this interval;
application ABI compliance does not require DF to be clear between instructions
inside the copy.

Previously the common interrupt stub entered Rust with the inherited DF.
The timer's `wake_expired_waiters` can remove a non-final wait-queue entry.
That operation shifts subsequent entries forward using kernel `memmove`, whose
forward string-copy path assumes DF is clear. With inherited DF=1, string
instructions instead write before the destination buffer, corrupting kernel
memory. Syscall entry independently had the same invariant violation because
IA32_FMASK masked IF alone.

This is a confirmed corruption path consistent with the recorded GUI-recycle
panic at RIP/address 0. The historical log did not contain registers or a
stack trace, so its complete final chain to the null instruction fetch cannot
be reconstructed. Repeated GUI passes alone are not evidence that an
intermittent corruption mechanism has been removed.

## Fix

`kernel/src/arch/x86_64/interrupt_entry.rs` executes `CLD` in the common entry stub before any
Rust/C handler. The CPU's interrupt frame keeps the original RFLAGS. Normal
`IRETQ` and the preemption context therefore restore the interrupted direction.

`kernel/src/arch/x86_64/syscall_entry.rs` programs IA32_FMASK with IF and DF (`0x600`). The original
user flags remain in R11 and are restored on return. No saved flags are
sanitized, no interrupt is disabled for the duration of a copy, and no syscall,
privilege or userspace ABI contract changes.

## Executable regression

The existing `boot-smoke-tests` profile now checks live DF at Rust interrupt and
syscall entry. The checker captures flags before its own `CLD`; this allows a
safe panic diagnostic for a broken stub without hiding the failure. Production
builds omit the checker and its counters.

The regression covers:

- A kernel `STD; INT3` interval: DF is clear inside the real ISR and set again
  after IRET, then explicitly cleared before returning to Rust.
- A ring-3 `STD; SYSCALL` interval: GetPid succeeds and the caller's DF remains
  set on return, before its own CLD.
- Two CPU-bound user threads with DF set during their assembly loops and
  distinct XMM patterns. Real timer interrupts must observe saved user DF=1;
  the process runner requires both those interrupts and actual preemption.
  Each worker checks its restored DF and XMM data before exiting.

No Rust/C calls are made by the interrupted code between STD and CLD. The
ring-3 test uses hardware timers; user INT3 permissions remain unchanged.
Existing thread lifecycle, join, fault isolation and teardown checks remain.

Both negative controls were observed in QEMU before accepting the fix:

1. Without ISR CLD, the kernel INT3 test failed with live DF=1024.
2. With ISR CLD but the former syscall mask `0x200`, the ring-3 GetPid test
   failed with live DF=1024.

Both failures reported `[ENTRY-DF] FAIL inherited direction flag`. Full passing
runs require the original marker budgets plus the three new DF markers in
`tools/boot_markers.json` and `tools/gui_smoke_markers.json`.

Run from the repository root, serializing builds and virtual machines:

```sh
(cd kernel && cargo build --release --features boot-smoke-tests \
  -Zbuild-std=core,alloc,compiler_builtins \
  -Zbuild-std-features=compiler-builtins-mem -Zjson-target-spec)
python3 tools/qemu_test.py --build --markers-file tools/boot_markers.json \
  --post-boot-delay 3 --settle 4 --cmd-timeout 90 \
  --timeout 360 --boot-timeout 180 --accel kvm
```

Repeat the identical image on TCG by omitting `--build` and selecting
`--accel tcg`. GUI smoke uses its existing documented GUI configuration and
ready marker. The whole-scene rendering budget of 16 ms is separate from this
kernel entry fix.
