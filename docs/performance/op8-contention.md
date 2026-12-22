# OP8 IPC contention and bulk I/O

The kernel now places inboxes in 16 cache-line-aligned shards selected by
recipient PID. Send, receive, readiness and teardown acquire only the
recipient shard. Each inbox still has its own 128-message FIFO. Per-shard
sequence numbers occupy distinct residue classes, so a reservation cannot
match a packet from another shard. Send still holds the target task scope
through admission and publication. Wakeups and destruction of detached
descriptor references happen after the IPC guard ends.
[IPC implementation](../../kernel/src/ipc/mod.rs)

The stats syscall takes an ordered snapshot of all shards. The obsolete IPC
shared-memory allocator had no callers. Shared frames live in the VM object
registry, and the legacy stats field retains its previous zero value.
[Shared frame registry](../../kernel/src/process/shared_vm.rs)

## Workloads and counters

The IPC fixture starts one or three independent process pairs. A coordinator
releases all clients for each trial and records elapsed time until every
client replies. Each pair completes 256 round trips per trial. The fixture
checks sender, sequence, rights where applicable and every payload word.
Three active pairs exchange 24 MiB per trial with 16 KiB inline messages
split into 256-byte packets, or 96 MiB with 64 KiB payloads in persistent
mappings or fresh attached objects. The coordinator and clients check normal
exit for every child. Each boot retains one warmup and five measured trials.
[Guest IPC fixture](../../assets/tcc/performance_ipc_copy.c),
[Matrix driver](../../tools/ipc_contention_bench.py)

The smoke profiler samples one attempt in 31 for each scope on each guest
CPU. Its inbox and shared-registry records bracket lock wait and hold with
the local TSC, including a timestamp cost in each measured interval. A
failed first acquisition attempt counts as contended. Selected IPC and
mapping syscalls, bulk reads and writes of at least 16 KiB, and `fsync` use
guest HPET wall time. Nested syscall and lock intervals can overlap. The
existing IRQ probe counts outer Rust interrupt guards entered with IF set and
captures their maximum duration. HAL entry and IRQ handler intervals lie
outside that measurement. Counter output is aggregated after the workload.
[Profiler](../../kernel/src/ipc/profile.rs),
[IRQ guard probe](../../kernel/src/sync/irq_off_probe.rs)

For the storage path, the sequential DunitFS fixture records 4 and 64 KiB
transfers, measures explicit flushes and compares the persisted bytes on a
separate boot. The bulk syscall measurements include the emulated driver work.
The lock samples identify the inbox and shared registry. Controller-local lock
wait and hold, physical media time and guest cache-coherence events remain
unmeasured. [DunitFS fixture](../../assets/tcc/performance_dunitfs.c),
[Storage runner](../../tools/dunitfs_bench.py)

The IPC RSS snapshots bracket the workload on each client. A persistent
64 KiB mapping adds 16 borrowed leaf pages per client and returns to zero
after teardown. Fresh objects are checked after each transfer and at process
exit. The RSS snapshots cover quiescent checkpoints. Transient peak RSS while
a fresh attachment is mapped remains unmeasured.

## 7 December 2026 KVM results

The two full terminal smoke images used a byte-identical initrd and the
same profiler. One used the original global inbox lock and the other used
recipient shards. QEMU 11.1.4 ran with KVM, SeaBIOS, q35, 512 MiB and HPET
on the Ryzen 5 5500. The runner and guest shared affinity to six separate
physical cores, CPUs 0–5. The IPC series used 24 boots, with profiling
enabled in half. [Raw samples and provenance](op8-contention-kvm-2026-12-07.json)

| Workload | Pairs | vCPUs | Global lock median (ms) | Shards median (ms) |
| --- | ---: | ---: | ---: | ---: |
| Inline, 16 KiB | 3 | 1 | 939.747 | 940.684 |
| Inline, 16 KiB | 1 | 4 | 295.561 | 298.806 |
| Inline, 16 KiB | 3 | 4 | 304.097 | 304.085 |
| Inline, 16 KiB, reverse boot order | 3 | 4 | 304.428 | 302.693 |
| Persistent mapping, 64 KiB | 3 | 4 | 82.822 | 82.746 |
| Fresh attachments, 64 KiB | 3 | 4 | 92.338 | 92.146 |

The table uses unprofiled group wall time. The measured trial ranges
overlap for each comparison. The three-pair inline runs cover 768 round
trips per trial. Their five-trial ranges were 303.31–306.83 ms and
303.67–305.32 ms in the initial comparison. The reverse-order runs gave
304.03–306.34 ms and 301.58–304.31 ms.

| Profiled three-pair inline run | Sampled inbox acquisitions | Contended share | Mean wait (TSC ticks) | Mean hold (TSC ticks) |
| --- | ---: | ---: | ---: | ---: |
| Global lock | 38,853 | 8.54% | 145.7 | 649.6 |
| Shards | 38,832 | 1.10% | 100.0 | 524.1 |
| Shards, reverse order | 38,862 | 1.08% | 99.3 | 531.4 |
| Global lock, reverse order | 38,867 | 8.61% | 152.0 | 651.1 |

Sharding reduced sampled lock wait by 31–35% on the three-pair inline
workload. Separate runs with the profiler increased that scene's median
wall time by 4.3–5.4%. The IPC syscall samples recorded zero outer Rust IRQ
guards in these runs. Same-recipient queues still serialize by design.

The storage runs used separate AHCI and VirtIO-blk scratch images under the
sharded kernel. Each bus passed installer rollback, clean fsck, write and
`fsync`, and byte-for-byte readback after reboot. The table reports the
sampled 64 KiB Rust syscall spans, including copies and driver work.

| Bus | Read mean / max (µs) | Write mean / max (µs) | Sampled `fsync` (ms) |
| --- | ---: | ---: | ---: |
| AHCI | 89.8 / 131.5 | 1,819.8 / 2,404.2 | 5.86 |
| VirtIO-blk | 56.9 / 76.9 | 1,794.7 / 2,370.1 | 6.10 |

Each read and write entry uses seven samples from 192 calls. Each flush
entry is one sample from twelve calls. All sampled storage calls recorded
zero outer Rust IRQ guards. The VirtIO read-ahead regression checked both
read orders, cross-sector patches, extent reuse and a clean filesystem.

Native regressions passed for descriptor passing and exhaustion rollback,
capability permissions, WaitSet readiness, sparse mappings and OOM recovery,
and file operations. The existing 4 KiB single-pair inline and shared-page
benchmarks verified their original checksums and exact user-copy counts.
Host tests covered FIFO contention, cross-inbox reservation rejection,
short reads, DMA recovery and user-copy races. ABI conformance and the
production kernel compile check also passed.

## Reproduction

```sh
taskset -c 0-5 python3 tools/qemu_test.py --build --accel kvm --cpus 4 \
  --markers-file tools/waitset_markers.json --timeout 240
taskset -c 0-5 python3 tools/ipc_contention_bench.py \
  --iso build/microkernel.iso --output build/performance/ipc-contention
taskset -c 0-5 python3 tools/dunitfs_bench.py --accel kvm --cpus 4 --profile \
  --iso build/microkernel.iso --bus virtio --output build/performance/dunitfs-profile
```

The integrated reference replays the ten planned plain/profiled IPC boots
from their full serial logs and boot metadata using the same fixed-work
verifier as the standalone benchmark. It rejects disagreement with the
retained result file before reporting the group medians. This is a replay
of recorded workload and cleanup, not a new speed threshold, accelerator
witness or verification of historical aggregates without their raw logs.
