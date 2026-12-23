# OP8 memory, IPC and filesystem measurements

The kernel keeps bounded caches of small blocks per CPU and refills them from
the shared free list in batches. Warm allocations and frees use the local
cache lock and local counters. A cache holds at most 42 KiB of free blocks.
When a request exhausts the shared list, the allocator returns cached blocks
to the list and coalesces them before asking the PMM for more backing. The
shared free-list lock and magazine locks are released during PMM growth.

The page cache links unpinned frames in release order using existing frame
records. Eviction starts at the oldest eligible frame without scanning pinned
entries. Releasing the last reference to an active frame needs no metadata
allocation. Pinning removes an eligible frame from the queue. Invalidation
removes the file generation from the cache and retains outstanding mappings
until their owners release them.

## Host heap measurements

The benchmark uses the real kernel allocator and kernel spinlock in a host
process. It verifies 524,288 allocation/free pairs per trial, with batches
of 16 blocks of 48 bytes, distinct payloads, and full recovery of the initial
1 MiB heap. Each worker has a simulated CPU index. Each worker count ran one
warmup and five measured trials on an AMD Ryzen 5 5600 with affinity 0–7
(six physical cores, two SMT siblings) and no CPU quota. Both binaries used
Rust 1.100.0-nightly (`67854e511`) with `-O`. The baseline allocator came
from `e719d20d5ae96dd0bccfcdd0d2c690c8dade1c36`.

| Workers | Baseline median (ms) | Per-CPU caches median (ms) |
| --- | ---: | ---: |
| 1 | 4.738 | 4.927 |
| 2 | 24.944 | 2.473 |
| 4 | 59.374 | 1.946 |
| 8 | 89.983 | 1.316 |

The single-worker ranges overlap. These samples isolate warm small-block
contention in a fixed host workload.

| Workers | Baseline trials (ns) | Per-CPU cache trials (ns) |
| --- | --- | --- |
| 1 | 4423685, 5124679, 5471146, 4580914, 4547773, 4738052 | 4818471, 4925960, 4926981, 5364038, 4807311, 4975460 |
| 2 | 36438487, 24429794, 23985167, 32062283, 34743541, 24944210 | 2791797, 2523890, 2467631, 2473381, 2425210, 2473731 |
| 4 | 61020920, 59929139, 59373684, 58441371, 61242588, 59022706 | 2405861, 2547370, 2034484, 1946144, 1346419, 1693206 |
| 8 | 91973941, 89982728, 89169984, 95311495, 92825717, 87864516 | 1521118, 1315989, 1291069, 1327269, 1249940, 1704897 |

Trial zero, the first sample in each row, is the warmup. Source SHA-256
checksums for this run follow.

```text
b9f8ae976d4cfecfc3912e3249db98876d653ce282c55c50d3b1ee7411a5a619  baseline allocator.rs
501e08a85b24f269632d35a8427a3cdf72a6783c54112965952b122d7343008c  kernel/src/allocator.rs
a311a34d555a77f2ceb17ebb828d68b4c9d5faa01b21c4d23602eb406be0a266  kernel/src/allocator_core.rs
5f7996334e6c903ad7e90ff2dec9fe322afc3b81d467852e6685b8284a94a5b0  tools/test_memory_host.rs
```

The measured copy of `allocator_core.rs` includes a trailing blank line
removed before committing.

```sh
rustc -O --edition=2021 --test tools/test_memory_host.rs -o /tmp/dunit-memory-tests
/tmp/dunit-memory-tests
taskset -c 0-7 /tmp/dunit-memory-tests --ignored --nocapture heap_fixed_work
```

The baseline used the same `cpu` module and `heap_fixed_work` test appended
to the test harness at the baseline revision. The ordinary host suite passed
18 tests, including concurrent live-byte checks and recovery across CPU
caches and size classes without growing the heap.

## Native validation

The full terminal smoke ISO was built through `tools/qemu_test.py --build`
using `limine_test_terminal.conf`, Rust 1.102.0-nightly (`5989b83b1`),
and the pinned musl (`78efb09d`) and TinyCC (`b975c738`) revisions.
QEMU 11.1.2 ran q35 with TCG, four vCPUs, 512 MiB and standard VGA.
The guest reported `dispatch_cpus=4` in each run.

| Scenario | Contract | Observed result |
| --- | --- | --- |
| File-backed `mmap` | `tools/m6_mmap_cache_markers.json` | Shared read-only pages, copy-on-write isolation, retry after ENOMEM and file-generation invalidation |
| Process OOM | `tools/m6_scale_oom_markers.json` | Sparse 256 MiB and 1 TiB reservations, page-table reclamation and clean process recovery |
| VirtIO DunitFS install | `tools/m7_installer_virtio_markers.json` | Rollback, successful reinstall and fsck on a 256 MiB scratch image |
| DunitFS write and restart | `tools/m6_persist_{write,verify}_markers.json` | Separate boots wrote and read back 131,072 bytes with checksum `b4c071280fb62325` from the same disk |

The host storage suite passed 21 tests. The PMM probe checked 80,000 mixed
transactions and reclaimed all 239,984 frames it allocated. Each native
marker contract passed. The ISO, build output and full serial logs are in
`build/performance/op8-current/`.

```text
08167a84f87fdee92a03364f73f2a631bb3da01ac6931655898c499881228dae  microkernel.iso
d85e3402e0c3aefe528c04792d0cf8e162ab4d93a159e65a16af2846ae03c93e  kernel.elf
```

The native runs above establish correctness on the exercised emulator.

## MemFS lookup

MemFS uses ordered maps for paths, node IDs and backend handles. The path map
and linked nodes share path storage. Node IDs keep directory iteration in
creation order. Removing a path leaves its node accessible to open descriptions.
The last close reclaims that node using its open count. Subtree rename updates
the path map under the filesystem lock.

Before and after runs used byte-identical initrds, including the TinyCC-built
fixture source and all application payloads. Both terminal smoke images used
Rust 1.102.0-nightly (`5989b83b1`) and the pinned musl and TinyCC revisions
listed above. Runs used QEMU 11.1.2 on an AMD Ryzen 5 5600 with q35 TCG,
standard VGA, four vCPUs, 512 MiB and `dispatch_cpus=4`. Each scene uses
guest HPET monotonic time with 10 ns resolution.

The fixture creates 1,024 one-byte files and visits them in a deterministic
permutation. Each trial checks 8,192 file sizes or 8,192 open/read/close cycles
and validates the checksum. Its setup also verifies that two old handles
still read the original byte after a subtree rename, unlink and replacement.

| Scene | Before median (ms) | After median (ms) |
| --- | ---: | ---: |
| `stat` | 712.861 | 48.327 |
| Open, read one byte, close | 2274.126 | 127.734 |

| Scene | Before trials (ns) | After trials (ns) |
| --- | --- | --- |
| `stat` | 723421380, 710804630, 712861490, 725964780, 719726930, 712016360 | 48897110, 48326950, 47931230, 47909960, 48964310, 48570780 |
| Open, read, close | 2276055180, 2274125770, 2283014350, 2296984380, 2257686590, 2265708900 | 128093720, 127734480, 125887410, 127041300, 128743350, 127822050 |

The first sample is the warmup. The remaining five samples per scene matched
checksums 8192 and 1044480. The serial transport split one baseline record
across successive stdout chunks. Joining those chunks recovered the original
JSON record and its elapsed time. Raw logs are in `build/performance/op8-memfs/`.

```sh
python3 tools/qemu_test.py --build --markers-file tools/op8_memfs_markers.json \
  --qmp-transport stdio --accel tcg --cpus 4 --boot-timeout 120 \
  --cmd-timeout 180 --timeout 320 --post-boot-delay 3 --settle 3
```

The baseline uses `kernel/src/fs/memfs.rs` from `e719d20` with the same OP8
heap and page-cache changes. Build identity for the measured pair follows.

```text
83f318a2f5aa7686cb15f52baae631b58da0ca47fc464dcd41705763c97d19a1  baseline memfs.rs
cfaab863d913eafd35520cb36c45e86a2bc9c77999fdfb36a5d10201218bf96d  indexed memfs.rs
aac654cf903d34f6c857b223e153bf074c4190f52178ca83a44cd7c4d28af932  baseline ISO
4ada7cb31e6d888bebb7d3f095099174e17efb63dda283038d2a113fdb75003e  indexed ISO
25540b38708bde964a6c76e54f8c062fbd615ffb1bf960b1f4705424aa732a5a  common initrd
```

On the indexed image, the nine native VFS ownership scenarios and the
file-backed `mmap` contract passed. A copy of the earlier VirtIO scratch disk
passed fsck and yielded all 131,072 saved bytes with checksum
`b4c071280fb62325` on reboot.

The measured scope is warm MemFS metadata and one-byte I/O. Directory
traversal, the memory footprint of the indexes and block I/O performance
remain unmeasured in this series.

## IPC payload copies

Two processes exchange one 4 KiB request and one 4 KiB reply per round trip.
The inline transport splits each page into 16 ordinary IPC messages of
256 bytes. The shared transport maps one capability-backed page in both
processes and sends a four-byte sequence number after writing it. Each timed
run reuses those mappings after setup. The fixture verifies every word,
the sender, message order, attenuated handle rights and both exit statuses.

Each mode runs 256 round trips per trial with one warmup and five measured
trials. The existing smoke-only pipeline profile counts successful ordinary
IPC payload copies at the userspace boundary. The window starts after the
mapping and readiness exchange. Its totals include the warmup, with
1,536 round trips and 12 MiB of application payload per mode. Counts cover
the from-user and to-user copies of inline data and sequence notifications.
Queue-internal copies, sender IDs, userspace reads and writes to the mapped
page, and mapping setup are outside those counts.

| Transport | Median without profile (µs/round trip) | Median with profile (µs/round trip) | From user | To user | Peak inbox depth |
| --- | ---: | ---: | ---: | ---: | ---: |
| Inline | 428.520 | 494.774 | 12,582,912 B | 12,582,912 B | 16 |
| Shared page | 264.049 | 274.632 | 12,288 B | 12,288 B | 1 |

The two profiled runs recorded zero queue overflows and counted 49,152
messages in each copy direction for inline IPC and 3,072 for shared-page
notifications. Enabling the full pipeline profile increased the median
by 15.5% and 4.0%, respectively. Timing comparisons use the unprofiled
pair and the full-profile figures record the overhead of that mode.

| Case | Trial durations (ns), warmup first |
| --- | --- |
| Inline, plain | 130356630, 109701180, 109546100, 107426340, 113860780, 113078250 |
| Shared, plain | 69103820, 67461830, 68166530, 68621100, 67596630, 66150150 |
| Inline, profiled | 126168520, 127617960, 126662140, 126167630, 126519840, 126963790 |
| Shared, profiled | 74949940, 73456750, 70305890, 70731020, 70278460, 69498550 |

All four boots used the same terminal smoke ISO built from `a6bb20b` with
the IPC changes, Rust 1.102.0-nightly (`5989b83b1`) and pinned musl and
TinyCC. QEMU 11.1.2 ran q35 TCG with four dispatch CPUs, 512 MiB and guest
HPET on the Ryzen 5 5600. The raw serial, per-run metadata and checksum
verification are in `build/performance/op8-ipc/`. The first attempt split
the final status line between stdout records. The measured series uses
a single write for that line.

```sh
python3 tools/ipc_copy_bench.py --cpus 4 --accel tcg
```

```text
ea7f4a27f44883d9ef22d7f497ed31970603e9830197a2bb8c35ea9c49aa65af  microkernel.iso
223f0ffd0d3b8cc0843508a95069f99ac519290e6b6c46043027b4c40e199991  kernel.elf
b40ccfde2a98f3e60bb71ea879f0d4ba0f4cb8707fd6b9ab0546f1922a441a2d  kernel/src/process/pipeline_profile.rs
7b000dc9c3529cf62a8f0ff52b90dbdae7359d86bef32fd6c5579bbabf03d051  kernel/src/syscall/mod.rs
cbad9203eaebbbdbedabb4fa8cc0c0968cc4f1aafcae253d54e161048c41e263  assets/tcc/performance_ipc_copy.c
```

The original IPC round-trip and clock checks, handle transfer, and IPC file
descriptor transfer passed on the same image. Host tests passed for IPC
locking, syscall wait scopes, and performance reporting. The production
kernel also passed the release compile check.

## Shared-buffer mapping costs

The matrix exchanges 256 B, 1 KiB and 4 KiB payloads. Each request and reply
contains the selected number of bytes. It compares four transports.

- Inline sends the payload in ordinary IPC messages of up to 256 bytes.
- Shared reuses a handle and a mapping in each process for the whole run.
- Remap reuses the same handles and maps and unmaps the page for each send
  and receive. Ordinary IPC still carries only the sequence number.
- Fresh creates a shared object for each send. The sender fills it through a
  writable mapping, unmaps it, attaches a read-only handle and closes its
  handle. The receiver maps the attachment, validates the payload, unmaps it,
  and closes the received handle.

The workload generates and validates words directly in the mapped page.
The desktop transfer codec and its private userspace snapshot have their own
costs. Each case runs with profiling disabled and verifies sender identity,
sequence, all payload words, and both exit codes. Each trial has 256 round
trips. A warmup precedes the five measured trials for each case.

| Payload | Inline (µs) | Shared (µs) | Remap (µs) | Fresh (µs) |
| --- | ---: | ---: | ---: | ---: |
| 256 B | 119.924 | 121.183 | 195.608 | 259.263 |
| 1 KiB | 185.659 | 145.666 | 223.315 | 286.561 |
| 4 KiB | 412.766 | 249.742 | 354.195 | 396.556 |

The medians are per round trip. Remapping the retained object added
74.426, 77.649 and 104.453 µs over a persistent mapping at the three
payload sizes. That difference includes four map/unmap pairs per round
trip. At 256 B, inline and persistent mapping samples overlap. At 4 KiB,
fresh objects have a lower median than inline IPC with overlapping sample
ranges of 391.517–409.863 and 408.095–414.924 µs.

All 12 cases used the same terminal smoke ISO on a Ryzen 5 5600 with
QEMU 11.1.2, q35 TCG, four dispatch CPUs, 512 MiB, and guest HPET. The
kernel binary matches the preceding payload-copy series. Build inputs use
Rust 1.102.0-nightly (`5989b83b1`) and the pinned musl and TinyCC revisions.
The raw serial and metadata are in `build/performance/op8-ipc-mapping/`.

| Case | Trial durations (ns), warmup first |
| --- | --- |
| Inline 256 B | 32500940, 30808420, 30206900, 30700540, 30452430, 31101670 |
| Shared 256 B | 32494880, 31951120, 30561030, 31022720, 31333060, 30706830 |
| Remap 256 B | 50594060, 50316260, 49478670, 50075650, 49124300, 50239080 |
| Fresh 256 B | 69678920, 67478790, 66272240, 66142590, 66371310, 67852480 |
| Inline 1 KiB | 48968430, 47528800, 48816050, 46689300, 49759410, 47159400 |
| Shared 1 KiB | 39327490, 37603410, 37290540, 37600720, 36810780, 37287670 |
| Remap 1 KiB | 58525980, 58702640, 56545270, 57168590, 56091290, 57895320 |
| Fresh 1 KiB | 77516140, 73359710, 72654080, 73220020, 75444430, 75453890 |
| Inline 4 KiB | 107770130, 106220470, 104806890, 105668170, 105842910, 104472240 |
| Shared 4 KiB | 66056790, 63934000, 64329440, 63489720, 63696460, 64804620 |
| Remap 4 KiB | 90505670, 91062340, 90380810, 90673950, 90376790, 92339580 |
| Fresh 4 KiB | 106348350, 100228310, 102605150, 101518450, 100962480, 104924920 |

```sh
python3 tools/ipc_copy_bench.py --mapping-matrix --cpus 4 --accel tcg
```

```text
354783e607a1bb67d2da49b3ac74aea0d19d918f7cef4f256895abe658b977d5  microkernel.iso
223f0ffd0d3b8cc0843508a95069f99ac519290e6b6c46043027b4c40e199991  kernel.elf
d59509a5ccbad64836c827d09c50040d1f27ce866e5a6660cbae7e382d443aa3  assets/tcc/performance_ipc_copy.c
```

## Guest process RSS

The smoke pipeline report walks the lower-half page tables of the process
that requests the report. It counts resident user leaf mappings, including
backed pages protected with `PROT_NONE`. RSS is the sum of owned and
borrowed leaf counts multiplied by the 4 KiB page size. The report records
inaccessible pages as a subset of RSS, page tables separately, and the
guest-wide PMM free count after releasing the process and address-space locks.

The same native probe ran in six fresh boots. The sparse case reserves
16 MiB and writes and verifies 32 pages at 512 KiB intervals. The alias case
maps a 64 KiB shared object at two distinct addresses, writes one mapping,
and reads the pattern through the other. The release case frees both the
sparse and shared mappings before taking its snapshot.

| Stage | Owned pages | Borrowed pages | Inaccessible pages | RSS (KiB) | Page-table pages | Extra PMM use (KiB) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Baseline | 31 | 0 | 0 | 124 | 7 | 0 |
| Reserve 16 MiB | 31 | 0 | 0 | 124 | 7 | 0 |
| Touch 32 pages | 63 | 0 | 0 | 252 | 16 | 164 |
| Protect the touched pages | 63 | 0 | 32 | 252 | 16 | 164 |
| Map one 64 KiB object twice | 31 | 32 | 0 | 252 | 9 | 72 |
| Release all probe mappings | 31 | 0 | 0 | 124 | 7 | 0 |

Sparse writes add 128 KiB of data and 36 KiB of page tables. The two aliases
add 128 KiB to RSS and use 64 KiB of shared frames plus 8 KiB of page tables
in PMM. The release run restores both accounting totals to baseline. PMM
is a guest-wide snapshot, while RSS counts each mapped alias in the process.

The six cases used the same terminal smoke ISO on QEMU 11.1.2 with q35 TCG,
four dispatch CPUs, 512 MiB and guest HPET. The image uses Rust
1.102.0-nightly (`5989b83b1`) and the pinned musl and TinyCC revisions.
Raw serial, per-run metadata and exact page deltas are in
`build/performance/op8-rss/`.

```sh
python3 tools/rss_probe.py --cpus 4 --accel tcg
```

```text
c7335cb3821163f9cc00285cd8576ff751593d0c6b0a6c1cbcc643b7ace0393d  microkernel.iso
6d6af45bd2abea7e3714fe47eaf402370cc1d186584d2fcaaa4635981b141d77  kernel.elf
d9e85a02201a9854580f2f580f7d525df8fddb31f91db114f9edfb57bb2983f1  kernel/src/memory/vmm/rss.rs
cb06c5792ff5e02ce389617e429b0067ed257132a54ac89f683a975b2bd4c04b  assets/tcc/rss_probe.c
```

The file-backed mmap and process OOM contracts passed on the same image.
Both existing IPC profile cases retained their expected payload-copy counts
and emitted an RSS snapshot. The host page-table test and production release
compile check passed.

## Heap fragmentation

The mixed-size host fixture runs 64 rounds with 192 live allocations in a
fixed 1 MiB heap. It replaces a rotating third of the allocations each round.
Both scenes use payloads of 24 to 6,000 bytes. One alternates 8- and 16-byte
alignment and the other uses alignments from 8 bytes to 4 KiB. The fixture
checks the ends of each allocation and verifies full coalescing after cleanup.
After the timed region, it measures the largest successful allocation on a
4 KiB grid, with magazine reclamation allowed and PMM growth unavailable.

The large-allocation path now leaves alignment prefixes of at least 1 KiB
in the free list. Splitting every prefix produced 121 free-list runs and
slowed the aligned scene considerably. The 1 KiB cutoff retained 17 runs
while preserving the same largest successful request as the all-prefix split.

| Scene and allocator | Live payload (B) | Heap in use (B) | Free bytes | Shared free runs | Largest request (KiB) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Mixed, before | 264,768 | 292,224 | 756,352 | 6 | 720 |
| Mixed, after | 264,768 | 292,224 | 756,352 | 6 | 720 |
| Aligned, before | 264,768 | 347,632 | 700,944 | 8 | 664 |
| Aligned, after | 264,768 | 311,200 | 737,376 | 17 | 692 |

The aligned scene uses 36,432 fewer heap bytes and can satisfy a 28 KiB
larger request. Its median elapsed time increased from 169 to 196 µs.
The mixed scene medians were 87 and 91 µs with overlapping ranges.
Results were collected with Rust 1.99.1 (`58cf8f9c3`), `-O`, and CPU affinity
2 on the Ryzen 5 5600. The baseline takes `allocator_core.rs` from `a6bb20b`
and uses the same benchmark source. Raw timings and cutoff comparisons are
in `build/performance/op8-heap-fragmentation/`.

```sh
rustc -O --edition=2021 --test tools/test_memory_host.rs -o /tmp/dunit-memory-tests
/tmp/dunit-memory-tests
taskset -c 2 /tmp/dunit-memory-tests --ignored --nocapture heap_fragmentation
```

## Raster application RSS

The OP7 SDK fixture renders a 1024 × 576 ARGB scene. It runs 192 frames
across serial and parallel trials and verifies equal checksums and frame
completion. Smoke-only `SYS_DEBUG_LOG` selector 10 samples the calling
process without opening a scheduler or IPC profiling session. The live
checkpoint is taken after the final frame, with the window, worker and
working pixel arrays still allocated.

| Checkpoint | Owned pages | Borrowed pages | Inaccessible pages | Page-table pages | RSS (KiB) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Before the window opens | 78 | 0 | 0 | 9 | 312 |
| First frame drawn | 78 | 576 | 0 | 10 | 2,616 |
| Live after the last frame | 1,298 | 1,152 | 2 | 15 | 9,800 |
| Worker joined, window closed, arrays dropped | 1,232 | 0 | 0 | 12 | 4,928 |

During rendering the two shared frame buffers contribute 4.5 MiB.
Window close releases both mappings. Joining the worker releases its stack.
The SDK's userspace allocator retains freed anonymous heap space for reuse,
including the pages touched by the raster arrays. The last snapshot was
taken before process exit. These samples cover the SDK client at four
checkpoints. Compositor RSS and any transient peak between checkpoints
require separate measurements.

```sh
python3 tools/test_sdk_gui_fixture.py raster --markers-file tools/op8_raster_rss_markers.json \
  --run-dir build/performance/op8-application-io/raster --qmp-transport stdio --accel tcg --cpus 4
python3 tools/rss_probe.py --raster-serial build/performance/op8-application-io/raster/qemu-serial.full.log
```

The final marker and numerical checks passed with four QEMU 11.1.2 TCG
dispatch CPUs, 512 MiB, q35, standard VGA and HPET. Raw results are in
`build/performance/op8-application-io/raster-3/`.

## Host cache counters

The two binaries from the fixed 48-byte allocator comparison above ran on
the Ryzen 5 5600 with CPU affinity 0–7. Each execution covers the full
1/2/4/8-worker matrix, including setup and checks. Linux `perf_event_open`
counted userspace events in the benchmark process and all of its workers.
Each binary had a warmup execution and five measured executions, with order
alternating. For every recorded event, running time equaled enabled time.

| Generic hardware event | Shared-list allocator median | Per-CPU caches median |
| --- | ---: | ---: |
| Instructions | 2,791,945,066 | 2,024,910,508 |
| Cache references | 91,320,092 | 901,824 |
| Cache misses | 65,007,433 | 197,924 |

These are aggregate host events for the earlier per-CPU cache change. Raw
counts and the Linux counter helper are in
`build/performance/op8-heap-fragmentation/pmu/`.

```sh
taskset -c 0-7 perf stat -e instructions:u,cache-references:u,cache-misses:u \
  /tmp/dunit-memory-tests --ignored --nocapture heap_fixed_work
```

## Allocator cache-line placement

The host experiment builds the same allocator and test harness twice. The
dense variant removes `#[repr(align(64))]` from `AlignedCpuCache`. Each CPU's
magazine then occupies 176 bytes with alignment 8. The production layout
uses 192 bytes with alignment 64 and keeps adjacent magazines on separate
64-byte lines. The two variants use the same size classes and refill rules.

| Workers | Dense median (ms) | Aligned median (ms) |
| --- | ---: | ---: |
| 1 | 5.931 | 5.697 |
| 2 | 14.458 | 2.922 |
| 4 | 10.280 | 1.684 |
| 8 | 5.264 | 1.457 |

Each median uses 25 timed trials of 524,288 allocation/free pairs. Six
executions per build alternated order on the Ryzen 5 5600 with affinity
0–7. The first execution and first trial per worker count are warmups.
The same `-O` Rust 1.99.1 compiler built both executables. The one-worker
ranges overlap. Across the full matrix, the dense and aligned versions
retired 2.222 and 2.214 billion userspace instructions, with 15,185,284
and 202,011 generic hardware cache misses, respectively. These totals
measure the effect of cache-line separation on this workload. Identifying
individual cache-line transfers would require sampled coherence events.
The production layout is the existing aligned variant. Raw runs are in
`build/performance/op8-virtio-vfs/cache-layout/`.

## Sequential DunitFS I/O

The fixture writes two 2 MiB files on a disposable image with native file
requests of 4 KiB and 64 KiB. Pinned musl currently caps each `read` and
`write` at 4 KiB, so the fixture uses native calls for the timed transfers
and the musl wrappers for `open`, `fsync` and `close`. Each scene alternates
order over six trials. The first write allocates the extent and the next
five overwrite it. Timing excludes data preparation and verification.
The harness uses separate boots for installation, write and read. The
first read of each file follows the reboot and serves as a warmup. Each
read verifies the last written generation byte for byte and checks EOF.

| AHCI scene | 4 KiB requests | 64 KiB requests |
| --- | ---: | ---: |
| Syscalls per 2 MiB transfer | 512 | 32 |
| Write median (ms) | 5,968.393 | 528.631 |
| Explicit `fsync` median (ms) | 31.779 | 16.458 |
| Read median (ms) | 13.415 | 2.764 |

The measured write ranges were 5,256–9,528 ms at 4 KiB and 305–2,451 ms at
64 KiB. AHCI flushes at the end of a block-layer write. The explicit
`fsync` measures DunitFS metadata commit separately. Both data files and
the 131,072-byte musl persistence fixture survived the read boot. Installer
rollback, torn-commit recovery, degraded read-only mount and clean fsck all
passed in the AHCI series. This measures sequential guest I/O with QEMU's
default host caching. Cold host media, physical storage and concurrent
clients require separate measurements.

The VirtIO installer passed. During the timed write boot, the device went
offline and confirmed reset before releasing DMA. The native 4 KiB write
returned `EIO` at offset 1,708,032 in trial 2. An earlier run also took the
device offline under 4 KiB writes. See
[VirtIO completion and persistence](#virtio-completion-and-persistence)
for the timed-poll change and repeated measurements.

```sh
python3 tools/dunitfs_bench.py --iso build/microkernel.iso --bus ahci --accel tcg --cpus 4
```

The raster and storage series used the same smoke ISO built from `a6bb20b`
with the OP8 changes, Rust 1.102.0-nightly (`5989b83b1`), musl `78efb09d`
and TinyCC `b975c738`. The production release compile and ABI check passed.
The host heap/ELF and storage suites passed 19 and 21 tests respectively.
File-backed `mmap` and process OOM passed on the measured image. KVM was
unavailable on this host. The raw timing summaries, metadata and serial
logs are in `build/performance/op8-application-io/`.

```text
8cb9bbdb22eb3b50f8335670a698b936d08e995362b14e6be9d9ce979b6b8dbf  microkernel.iso
269baba4a63dc42f7477a7ab3c3ff4b2bb79e341cde81076cc1511d484200c58  kernel.elf
71b943d166fc8c841a2c3e93cbc8282738db5737639d5c4fbb76baa7d197cd1a  assets/tcc/performance_dunitfs.c
```

## VFS contention during disk writes

The descriptor table now pins open descriptions for userspace data and
metadata operations. Read, write, seek, `fstat`, truncate, `fsync` and
file-backed mapping I/O release the namespace guard before they enter the
backend. The last descriptor reference disappears from the table under the
namespace lock. Pending I/O keeps the description alive until its pin drops.
Backend locking keeps shared offsets and append's seek/write pair serialized.
Write and truncate capture the previous page-cache identity under the same
backend lock as mutation. This comparison predates the separate change to
the scope of native path operations.

The guest takes 8,192 `stat` samples on a one-byte MemFS file. In the loaded
case a thread in the same process writes 64 × 4 KiB to a separate AHCI-backed
DunitFS file. The fixture records intervals for individual calls, so it can
also report the latency of calls whose intervals overlap a write. Every
loaded trial checks all bytes and EOF after joining the writer. Each case
uses one warmup and five measured trials. The two boot images have
byte-identical initrds, and the harness copies the same prepared AHCI disk
for each boot.

| Run | Idle p95 / p99 (µs) | Loaded p95 / p99 (µs) | Overlap p99 (µs) | Median maximum under load (µs) |
| --- | ---: | ---: | ---: | ---: |
| Before | 6.56 / 11.33 | 7.55 / 22.71 | 21,819 | 38,469 |
| After | 11.02 / 14.63 | 11.97 / 20.95 | 21.42 | 125 |
| Before, reverse order | 6.61 / 10.82 | 8.03 / 33.14 | 10,249 | 23,970 |
| After, reverse order | 10.52 / 13.95 | 13.55 / 25.79 | 26.49 | 572 |

The median trial recorded 83–89 overlapping calls before the change and
8,192 after. The improvement appears in the overlapping p99 and maximum.
Idle p95 and p99 were higher on the changed smoke image in both pairs.
The loaded aggregate combines different overlap fractions, so report it
alongside the overlap-conditioned distribution. These are four-vCPU TCG
measurements. The raw trials and boot metadata are in
`build/performance/op8-virtio-vfs/vfs-*/`.

```sh
python3 tools/vfs_load_bench.py --iso build/microkernel.iso \
  --disk build/performance/op8-dunitfs/setup/dunit-scratch.img \
  --output build/performance/op8-vfs-load --accel tcg --cpus 4
```

## VirtIO completion and persistence

At the original spin limit, HPET recorded 787,743,730 ns of wait time.
The driver had submitted request 714 and the used ring was still at 713.
It processed this as a completion timeout and confirmed device reset
before releasing the DMA pages. An intermediate two-second deadline passed
one series and timed out in the other after 2,000,316,430 ns. The used index
was one behind the available index in that case too.

With HPET available, the driver polls up to five seconds per request.
During early boot and with interrupt-dependent clocks, the existing bounded
spin fallback applies. Polling takes no IRQ-off guard. A timed-out or invalid
completion takes the device offline and releases DMA only after confirmed
reset. The host model covers a valid completion past the boot poll budget,
time-based expiry, late completion after a failed reset, invalid completion
IDs and final page retirement. All 22 storage host checks passed.

Both four-vCPU TCG series on the host's Btrfs-backed disk and a control
series with its raw disk in tmpfs passed install, rollback, DunitFS
torn-commit recovery, `fsck`, and reboot verification for every byte of
both 2 MiB files. The separate 131,072-byte fixture also survived with
checksum `b4c071280fb62325` in each series. The table records medians
after dropping each series' warmup.

| Run | Write 4 KiB (ms) | Write 64 KiB (ms) | `fsync` 4 / 64 KiB (ms) | Read 4 / 64 KiB (ms) |
| --- | ---: | ---: | ---: | ---: |
| Btrfs, 1 | 6,008.933 | 528.573 | 31.401 / 32.003 | 14.526 / 3.308 |
| Btrfs, 2 | 3,520.393 | 283.664 | 17.454 / 16.464 | 14.886 / 3.344 |
| tmpfs | 18.501 | 3.711 | 0.964 / 1.078 | 14.329 / 3.551 |

Moving the backing disk to tmpfs greatly reduced write and sync latency.
The control keeps persistence across guest boots for the lifetime of the
host file. Attributing individual Btrfs stalls and establishing physical
device timing remain separate measurements.

```sh
python3 tools/dunitfs_bench.py --iso build/microkernel.iso --bus virtio \
  --accel tcg --cpus 4 --output build/performance/op8-dunitfs-virtio
```

Native VFS ownership, dup, seek, file mutation, thread stress, IPC descriptor
transfer, file-backed `mmap` and process OOM passed. The host VFS/capability
and IPC suites also passed. A production terminal boot read the VirtIO
read-only fixture, refused block writes and installation, and preserved the
complete disk SHA-256. The final release compile and ABI check passed.
All measurements use QEMU 11.1.2, q35, 512 MiB and four dispatch CPUs. The
smoke builds use Rust 1.102.0-nightly (`5989b83b1`), musl `78efb09d` and
TinyCC `b975c738`. This host lacks `/dev/kvm`. Raw serial, metadata and
timing JSON are in `build/performance/op8-virtio-vfs/`.

```text
0d0c6963e165b6c2dce8a67c440ca811b68483a3c8a32267ee1c16f3d9f6ff8c  final ISO
8bcaf6f6f8470df653b26ac519830d6eb586c330bab46d36f986c7c5c757638a  final kernel
f53f1f56a0edaee06b861aa2ee5d3e9ddf961bb6ede6fef6634000a977895611  common initrd
```

## VFS path operations under disk contention

Native path operations now resolve and pin the selected mount before
acquiring its backend lock. Structural mutations check the normalized path
that selects the mount. Rename resolves both paths under one
namespace guard and checks that they select the same backend. An open
reserves descriptor capacity before invoking a backend with create or
truncate flags. Successful opens publish a fresh descriptor, and failed
opens return the reservation. Kernel executable and interpreter readers use
owned backend descriptions. Recovery-console administration still has paths
that hold the namespace during backend work.

The `--path-waiter` workload adds a third guest thread to the earlier VFS
test. That thread makes 64 `stat` calls on the DunitFS file while another
thread writes it in 4 KiB chunks. Without the change, the DunitFS lookup
can hold the namespace while it waits for a write to release the backend.
The measured caller makes 8,192 independent MemFS lookups per trial.
The fixture verifies the disk file's metadata and all written bytes, and
requires overlap between DunitFS lookups and writes. Each boot runs one
warmup and five measured trials per mode.

| Run | Idle p95 / p99 (µs) | Loaded p95 / p99 (µs) | Overlap p99 (µs) | Median maximum under load (µs) |
| --- | ---: | ---: | ---: | ---: |
| Before | 8.07 / 15.24 | 8.96 / 26.24 | 25.90 | 21,638 |
| After | 9.32 / 12.50 | 8.32 / 17.64 | 21.52 | 212 |
| Before, reverse order | 8.06 / 15.32 | 13.60 / 27.51 | 45.65 | 15,645 |
| After, reverse order | 6.43 / 11.80 | 8.95 / 18.16 | 19.60 | 450 |

The median trial had 59–61 DunitFS metadata calls whose intervals
overlapped writes. Both image pairs used four QEMU 11.1.2 TCG dispatch
CPUs, the same initrd and a fresh copy of the same prepared AHCI disk.
The boot ownership check also exercises a pending open at descriptor
exhaustion, truncate rejection before backend mutation, and release of
capacity after a failed open. All four result sets and the raw serial
logs are in `build/performance/op8-path-ipc/vfs-*/`.

```sh
python3 tools/vfs_load_bench.py --iso build/microkernel.iso \
  --disk build/performance/op8-dunitfs/setup/dunit-scratch.img \
  --output build/performance/op8-vfs-path --path-waiter --accel tcg --cpus 4
```

## Multipage IPC transfers

The round-trip fixture also exercises 16 KiB and 64 KiB requests and
replies. At 16 KiB inline IPC sends 64 ordinary messages per request or
reply. The 64 KiB series compares the three shared-object modes. The
fixture validates every payload word, sender, sequence and attenuated
rights. It reuses mappings in the persistent case, remaps the retained
object in the second case, and uses a fresh attached object in the third.
All mapping teardown uses the full page-rounded payload length. A smoke
RSS snapshot checks the parent has zero borrowed leaf pages after cleanup.

| Payload | Inline (µs) | Persistent (µs) | Remap (µs) | Fresh (µs) |
| --- | ---: | ---: | ---: | ---: |
| 16 KiB | 1,473.827 | 692.807 | 869.177 | 960.410 |
| 64 KiB | | 2,485.063 | 2,772.832 | 2,871.328 |

The table gives median round-trip time in five measured trials following
a warmup. Each trial transfers 256 requests and replies. The runs used
QEMU TCG with four dispatch CPUs. Persistent mappings remove 176 µs of
median remapping cost at 16 KiB and 288 µs at 64 KiB. The timed region
includes generating and validating the payload at both endpoints. All
seven cases passed with zero borrowed pages in the cleanup snapshot.
Raw trials and boot metadata are in `build/performance/op8-path-ipc/ipc-multipage/`.

```sh
python3 tools/ipc_copy_bench.py --iso build/microkernel.iso --multipage --accel tcg --cpus 4
```

The measured images use the same Rust nightly and pinned musl/TinyCC as
the earlier series. The base kernel includes the earlier OP8 changes on
`a6bb20b`. The release compile, ABI check, VFS/capability and IPC host
checks passed. Native spawn and cwd actions, dynamic ELF loading, VFS
ownership, IPC file descriptors, `mmap` and process OOM also passed. The
4 KiB IPC copy regression retained the expected inline and shared totals.
A fresh VirtIO scratch disk backed by tmpfs passed installer rollback,
torn-commit recovery, `fsck` and byte-for-byte verification after a guest
reboot. KVM requires a runner with `/dev/kvm`.

```text
4ae57c4e19ce5588815b2b9a74e8a16ee4dbee1e37092416f234cc274b765f82  baseline ISO
e7a5d505e19d733a8efaf1f5f552c8c2ad84271ed902654364b87892abb6771f  updated ISO
1c256013b2b1497715fb87b42c9989b376abdffd8bbc00e4200d57786842a9ec  common initrd
e43419a9d20e12de5dbbc009f3c5c783c51c0e19dc5472a6fef9507d81d2cb64  VFS fixture
0764af390d2a173fce837f364e5df3d9d284755f177e53f88938c18f696c3d53  IPC fixture
```

## Interleaved DunitFS reads

DunitFS keeps two 32 KiB read-ahead windows per mounted filesystem, allocated
on demand. On a miss it refills the least recently used window. Writes and
extent release drop windows that overlap the affected sector range. Dropping
the window before writing also covers a device error after a partial write.

The fixture reads 256 KiB from each of two prepared files, starting at byte 17
and requesting 512 bytes per syscall. Each trial performs 1,024 calls and
checks all 512 KiB against the seeded contents. The guest alternates scene
order and runs one warmup and five measured trials per scene. Each boot uses a
fresh copy of the prepared image.

| QEMU AHCI run | Serial median (ms) | Interleaved median (ms) |
| --- | ---: | ---: |
| One window | 3.804 | 32.467 |
| Two windows | 3.538 | 3.571 |
| One window, reverse boot order | 3.894 | 33.032 |
| Two windows, reverse boot order | 3.548 | 3.614 |

Across the two boot orders the measured interleaved ranges were 32.21–33.91 ms
with one window and 3.48–3.79 ms with two. After the timed scene a second
descriptor patches bytes on both sides of a sector boundary. The fixture
checks the patch and the other file before and after `fsync`, then truncates
and regrows the first file and checks its bytes and EOF through the original
descriptor. The same coherence checks pass on VirtIO.

A separate QEMU VirtIO trace counts `virtio_blk_handle_read` events across the
whole boot and command sequence, including mount, filesystem check and
coherence checks. The same fixture and disk reduce device reads from 6,478 to
439 and sectors read from 401,917 to 15,607. The five-trial time comparison
above uses AHCI with tracing disabled.

```sh
python3 tools/dunitfs_bench.py --iso build/microkernel.iso \
  --readahead-disk build/performance/op8-dunitfs/setup/dunit-scratch.img \
  --output build/performance/op8-readahead/run --bus ahci --accel tcg --cpus 4
```

Prepare the disk with the [sequential DunitFS run](#sequential-dunitfs-io).
For the VirtIO trace use `--bus virtio --trace-virtio-reads` and another
output directory. The harness records the raw events and reports request and
sector totals in `results.json`. Raw trials, metadata and regression logs for
the measured images are under `build/performance/op8-readahead/`.

The 24-case host storage suite is a build-workflow check. Its read-ahead cases
verify that writes leave disjoint hits eligible and that a short refill
returns an error without publishing incomplete data. The release kernel
check and native file-backed `mmap`, process OOM, installer rollback,
torn-commit recovery, fsck and content verification across reboot all passed.
The booted pair uses QEMU 11.1.2 TCG, q35, 512 MiB, four dispatch CPUs,
Rust 1.102.0-nightly (`5989b83b1`), musl `78efb09d` and TinyCC `b975c738`.
The host has no `/dev/kvm`. Physical storage is unmeasured.

```text
cff60dcd51dd36c88a715e86023647d81be27ea2dc1ac55dd3244b8470b1e701  baseline ISO
36999d9999a1e9524258eb5dd115962edf4bf8f7c39ef712f47687e77fe4c8d8  updated ISO
f347d5b7020219b660e5d36f6eb700c6e87a013e145819e0c390f37c54598158  common initrd
1482aee8e171b83af95069f6831d3c67fff558a947e529e7d05247b814e85889  prepared disk
8186e366b5ee491b7d9885f738c10c051b5ad6cab6ff3a6b77a105642f24b1bd  C fixture
```

### Sector-granular read-ahead

An overlapping write or extent release now clears validity only for the
sectors it touches. A subsequent small read repairs the contiguous missing
run within its current extent, then exposes those bytes only after a full
block read. Untouched sectors and the second stream stay eligible, and large
aligned reads still take the direct path. Each existing window retains one
64-bit validity mask; the two 32 KiB buffers and their allocation policy are
unchanged.

The host storage suite warms both windows, then repeats one sector overwrite
and four checked interleaved byte reads 32 times. Against `08954a4`, the
workload transferred 1,048,576 to 16,384 read bytes after warmup, with 32 block
callbacks and payload checksum 8720 in both cases. This counts bytes at the
existing host memory-device callback, not VM or controller latency. Tests
also verify short-write and short-read retry, a cache hit stopping before an
invalid sector, and repair bounded by the current extent and window end.

A separate stock Full Terminal QEMU TCG boot on VirtIO-blk completed six
alternating serial/interleaved pairs, each trial reading 524,288 bytes in
1,024 calls. It verified the streams, an in-place patch, `fsync` and extent
reuse before the client exited cleanly. Boot `fsck` was clean and VFS handles
were retired. The runner used a private copy of a reboot-verified sequential
seed and left the original seed hash unchanged. The copy was not rebooted
after the patch. The QMP command window counted 223 reads and 12 writes with
zero failed or invalid operations. The whole-boot trace counted 298 read
requests and 14,286 sectors. Neither counter isolates sector repairs or
establishes a paired speedup, Btrfs result or physical-storage behavior.

```sh
rustc --edition=2021 --test tools/test_storage_host.rs -o /tmp/dunit-storage-test
/tmp/dunit-storage-test readahead:: --nocapture
```

## XFR1 shared attachments

The clipboard and drag-and-drop transport now writes the `XBD1` header and
body directly into the newly mapped shared object. The receiver reads the
header into a stack array and copies the body into its final private vector
with volatile reads. This removes one full-body copy and one temporary heap
allocation at each endpoint per attachment. The receiver checks the private
header and unmaps the attachment before passing the owned payload to callers.
The wire header, attachment rights and 16 MiB blob limit are preserved.

The fixture exchanges real XFR1 attachments between two guest processes
through `Packet::blob`, `Outbox` and `read_blob`. It checks the sender,
sequence, semantic arguments, read/map rights, every payload byte, and clean
exit of both endpoints. Each body size uses one warmup and five measured
trials of 16 round trips per boot. Timing covers the transport, mapping
lifecycle and verification. Desktop input, broker work and rendering are
outside the timed scene.

| Body per direction | Baseline (µs) | Updated (µs) | Baseline, reverse order (µs) | Updated, reverse order (µs) |
| --- | ---: | ---: | ---: | ---: |
| 4 KiB | 400.353 | 349.051 | 408.379 | 352.739 |
| 64 KiB | 2,017.561 | 1,068.613 | 2,069.880 | 1,089.453 |
| 1 MiB | 24,125.909 | 10,263.039 | 24,243.054 | 10,253.504 |

The table gives median time per round trip. The 4 KiB trial ranges overlap
in the first pair. Across both boot orders, all measured 1 MiB trials were
24.03–24.32 ms before and 10.18–10.36 ms after. The baseline fixture links
the transfer code from `a6bb20b`. Both variants use the same kernel and
minimal terminal composition with Rust 1.102.0-nightly (`5989b83b1`), QEMU
11.1.2 q35 TCG, four dispatch CPUs, 512 MiB and guest HPET on a Ryzen 5 5600.
Raw serial and image metadata are in `build/performance/op8-xfr1/`.

The GUI protocol and transfer unit tests passed. The native `transfer` DWM
fixture also passed, including clipboard reads after the source exited,
UTF-8 and custom drops, image bytes, and file-capability transfers. The
compositor reaped all three fixture clients. The DWM build used a copy of
the saved musl `78efb09d` sysroot for its compiler and linker inputs.

```sh
python3 tools/test_sdk_gui_fixture.py transfer_blob --cpus 4 --accel tcg \
  --run-dir build/performance/op8-xfr1/repro
```

```text
c10f772382e8eb0832a949222bf9c4ccf6751e02baaaccac89426e33e97bc270  baseline ISO
3083a3f044c05330023fa4f1c9bbdcdb2a4363a2cf8bff4128ef857fb3fcc39b  updated ISO
c5997dc49e9745eec42807e8dd7d2108370a14803615b8760cce2ea7297d6529  common kernel
```

## KVM storage and multipage IPC reference

The 6 December 2026 UTC series reused one full terminal smoke ISO from
`dd1abe8` for all 24 checked boots. QEMU 11.1.4 used q35 with KVM, four
dispatch CPUs, 512 MiB, and guest HPET. The Ryzen 5 5500 host restricted QEMU
and its launcher to logical CPUs 0–5, one thread per physical core. QEMU used
its default cache policy with disposable ext4-backed images. Each timed case
keeps one warmup and five measured trials.
[Raw trials and boot provenance](op8-kvm-2026-12-06.json)

| Bus | Write 4 / 64 KiB (MiB/s) | Read 4 / 64 KiB (MiB/s) | Explicit `fsync` 4 / 64 KiB (ms) | Serial / interleaved read (ms) | VFS overlap p99 (µs) |
| --- | ---: | ---: | ---: | ---: | ---: |
| AHCI | 6.17 / 82.07 | 53.48 / 732.79 | 2.005 / 1.998 | 1.804 / 1.925 | 14.28 |
| VirtIO-blk | 7.22 / 100.47 | 104.58 / 1124.49 | 1.806 / 1.893 | 1.240 / 1.254 | 13.88 |

Sequential throughput uses two MiB divided by the median elapsed transfer
time. VFS overlap p99 is the median of per-trial p99 values for MemFS
lookups overlapping disk writes. The median trials had 2,520 overlapping
lookups on AHCI and 2,130 on VirtIO-blk. Both buses passed installer rollback,
torn-commit recovery, clean fsck, and byte-for-byte checks after reboot.
Read-ahead tests checked coherent writes, fsync and extent reuse. Read-ahead
and VFS loaded tests each used a private copy and left the source disks
byte-identical. The older TCG series used different hosts or backing setups.
The KVM numbers describe this guest and host cache configuration.

| IPC payload | Inline (µs) | Persistent mapping (µs) | Remap (µs) | Fresh object (µs) |
| --- | ---: | ---: | ---: | ---: |
| 16 KiB | 1153.39 | 96.55 | 115.63 | 132.31 |
| 64 KiB | | 309.14 | 335.44 | 341.07 |

The IPC table uses unprofiled median time per round trip. A separate set
of boots enabled the profiler. Across the six trials at 16 KiB, inline IPC
copied 48 MiB from userspace and 48 MiB to userspace. The reused-handle modes
each copied 12 KiB in each direction for the 4-byte notifications at both
payload sizes. Attached-handle transfers use a separate path outside those
ordinary IPC counters. All cases checked peer identity, payloads, rights and
worker exit. Profiled persistent mappings held 4 or 16 borrowed pages before
cleanup. Every IPC case ended with zero borrowed pages in the parent. The
shared backing retirement probe also passed as part of each smoke boot.
The initial profiled boot passed guest checks, and the host parser rejected
its two RSS records. The receipt retains that attempt separately from the
repeated series with explicit pre- and post-cleanup checks.

To reproduce, choose a fresh output directory and adjust the CPU affinity
to the reference host. The AHCI command builds the shared smoke image.

```sh
out=build/performance/op8-kvm-reference
run() { taskset -c 0-5 python3 "$@" --accel kvm --cpus 4; }
run tools/dunitfs_bench.py --bus ahci --output "$out/ahci"
iso=build/microkernel.iso
for bus in ahci virtio; do
    if [ "$bus" = virtio ]; then
        run tools/dunitfs_bench.py --iso "$iso" --bus "$bus" --output "$out/$bus"
    fi
    disk="$out/$bus/setup/dunit-scratch.img"
    run tools/dunitfs_bench.py --iso "$iso" --bus "$bus" --readahead-disk "$disk" \
        --output "$out/$bus-readahead"
    run tools/vfs_load_bench.py --iso "$iso" --bus "$bus" --disk "$disk" \
        --path-waiter --output "$out/$bus-vfs"
done
run tools/ipc_copy_bench.py --iso "$iso" --multipage --output "$out/ipc"
run tools/ipc_copy_bench.py --iso "$iso" --multipage --profile --output "$out/ipc-profiled"
```

The [competing-pair series](op8-contention.md) records the later lock and
syscall measurements, inbox sharding, and bulk storage profiles.

## DunitFS file resize

The 7 December 2026 UTC series times native `ftruncate` including its
metadata commit. Every trial writes and syncs a patterned 2 MiB file, shrinks
it to 1,572,881 bytes, then grows it to 2,097,143 bytes. Both boundaries cut
through sectors. Prefix verification, zero-extension readback, EOF checks,
and explicit `fsync` run outside the timed calls. Each boot keeps one warmup
and five measured trials.

| Bus | Series | Shrink before → after (ms) | Grow before → after (ms) |
| --- | ---: | ---: | ---: |
| AHCI | 1 | 47.913 → 5.167 | 642.533 → 20.081 |
| AHCI | 2 | 48.512 → 5.073 | 641.219 → 20.515 |
| VirtIO-blk | 1 | 45.235 → 4.947 | 618.453 → 19.185 |
| VirtIO-blk | 2 | 48.443 → 4.814 | 607.357 → 20.107 |

Medians come from QEMU 11.1.4 q35 KVM with BIOS, four dispatch CPUs, 512 MiB,
and guest HPET. The Ryzen 5 5500 host restricted the launcher and guest
threads to logical CPUs 0–5. Each group used a fresh 256 MiB raw image on
ext4 and QEMU's default cache policy. The baseline used the kernel at
`65740d1` and the same initrd as the candidate, including the benchmark
source. Series 2 reversed both bus order and the order of baseline and
candidate within each bus. [Raw trials and build hashes](op8-resize-kvm-2026-12-07.json)

Shrink keeps the allocated prefix and releases the suffix. It drops the
old full-prefix buffer and skips payload I/O. Growth reserves the required
extents once, preserves the live bytes in the old EOF sector, and zeroes
following blocks with transfers of up to 64 KiB. Seeked writes also clear
gaps before publishing a larger size. A failure during allocation or data
I/O returns the newly reserved blocks to the allocator. DunitFS v2 writes
payloads in place and publishes metadata through its two-slot commit.

The host fixture uses the real VFS and DunitFS over a memory block device.
It checks a fragmented shrink with metadata writes alone and verifies
suffix reuse after partial allocation and a short second DMA batch. It
checks the remaining prefix, the seeked-write gap, the interposed file,
read-ahead and the mapping cache key after a short overwrite. Closing all
open descriptions and a clean fsck complete the fixture.

All 24 measurement boots passed their installer, resize or reboot
contracts. Write boots exercised torn-commit recovery and explicit
`fsync`. Read boots verified exact persisted bytes and `EACCES` for
`ftruncate` on a read-only descriptor. Both checked a clean fsck.
The native musl file-ops suite passed on a separate AHCI scratch copy
and emitted `[FILEOPS] ftruncate_persist OK`. Both buses also passed the
4 and 64 KiB sequential I/O fixture and the interleaved read-ahead,
cross-sector write and extent reuse checks.

To reproduce, build a baseline with the benchmark changes in
`assets/tcc/performance_dunitfs.c` and `tools/dunitfs_bench.py` applied
to the base commit. The harness builds the image when `--iso` is omitted.
Keep each resulting full smoke ISO for reuse and run with fresh output
directories.

```sh
out=build/performance/op8-resize
for version in baseline candidate; do
    for bus in ahci virtio; do
        taskset -c 0-5 python3 tools/dunitfs_bench.py --resize --accel kvm --cpus 4 \
            --iso "$version.iso" --bus "$bus" --output "$out/$version-$bus"
    done
done
```

## DunitFS allocation bitmap updates

Shrink and growth rollback clear each released extent in the existing
allocation bitmap with masked endpoint bytes and one fill of the complete
bytes between them. Growth and format use the same path to set bits. The
operation adds no allocation or scratch buffer; first-fit, read-ahead
invalidation, metadata publication and device flushes are unchanged.

The host file-capabilities suite compares each update against a one-bit
oracle. A separate DunitFS v3 test shrinks fragmented data across bitmap
sector boundaries, reuses the first freed sectors, and compares every
persisted bitmap byte with an independent fixture, including the padding.
It checks the published slot CRC, clean fsck, and exact file and adjacent
payloads after remount. Existing v2 resize tests cover short-I/O rollback
and metadata-only shrink. Run the `Storage correctness` host checks in
[Build.yml](../../.github/workflows/Build.yml).

A separate full-profile QEMU TCG build of the bitmap change passed the
existing AHCI scratch-disk resize sequence. All six trials verified the
retained prefix and zero-filled growth; the reboot checked persisted bytes
and a read-only descriptor, and both disk boots reported clean fsck. The
observed kernel SHA-256 was
`bf4f0c2b0c2473a874bf088083b1f49dfed8bd1b824d38b43c84a716db683792`.

These checks cover correctness and the in-memory bitmap work. They do not
resolve or measure the remaining Btrfs-backed AHCI shrink and flush latency.

## DunitFS metadata checksum

DunitFS v2 uses a compile-time 1 KiB table to advance the reflected IEEE
CRC-32 remainder by one byte. Node records, superblocks and metadata slots
use the same function. A commit writes the inactive slot, publishes the
primary and backup superblocks in that order, then updates the active
generation in memory. The checksum tests verify standard IEEE vectors, a
slot produced by the Python installer and detection of a one-bit error.
[Checksum implementation](../../kernel/src/fs/dunitfs_crc.rs)

The 9 December 2026 host comparison hashes the 40 KiB slot emitted by
the installer for a 194,527-sector partition. Both functions produced
`c9233678` on every call. Rust 1.102.0-nightly (`61893d563`) compiled
both functions at `-O`. Each trial used 128 timed checksums after 16
warmup calls, on logical CPU 5 of the Ryzen 5 5600. Seven pairs alternated
baseline and candidate order. The table gives medians per checksum and
the observed trial ranges.

| Metric | Bit-at-a-time | Byte table |
| --- | ---: | ---: |
| Host wall time (µs) | 138.67 (138.50–141.11) | 74.00 (73.91–74.18) |
| Core cycles | 614,909 (614,623–616,124) | 328,073 (327,786–329,109) |
| Generic cache references | 692 (680–703) | 706 (690–863) |
| Generic cache misses | 18.3 (14.9–26.0) | 22.1 (19.9–27.8) |

Linux `perf_event_open` counted the benchmark task in host userspace.
All hardware events ran together for their full enabled times. The
table reduces cycles by 46.6%. Cache reference and miss ranges overlap.
Those counters aggregate across cache lines. Guest PMU and cache-line
ownership require separate measurements.

The paired guest images use the same full smoke initrd, x2APIC, and the
same I/O profiler. QEMU 11.1.4 runs q35 KVM with SeaBIOS, 512 MiB, four
dispatch CPUs and guest HPET. The Ryzen 5 5600 launcher and its threads
share affinity to logical CPUs 0–5, one per physical core. Each run uses
a fresh 256 MiB raw image backed by Btrfs and QEMU's default cache mode.
The image hashes identify the two kernels in this comparison.

```text
13c1c67f8ae09d58df1a932921d60f967a48d080f26c0e76e7b7ded467b93335  baseline ISO
28e7b1b4fd1a957e2c9f12d6b6ea5a50d2aed68a1131ca98283953839e47236f  candidate ISO
779ae3285469064d4a5b128a55385489e9acb31b8ddb2986fc7b15b1e8e480f0  baseline kernel
4ff9443dbfb75b797ae5c1e38d7b4342a1a030ac4c6996dd1ff73253ba98b552  candidate kernel
2a267fb26e252b9a929b1bbdea88013cc085188c49e410db68bcb3fb536e03bc  common initrd
```

The resize fixture verifies a 1,572,881-byte prefix and zero extension to
2,097,143 bytes out of an original 2 MiB file. Profiling is disabled for
these timings. Each image and bus combination uses one setup, one timed
write and one reboot readback. The table shows the median and range of
five timed trials after the warmup in each write boot.

| Bus | Operation | Baseline (ms) | Candidate (ms) |
| --- | --- | ---: | ---: |
| AHCI | Shrink | 6.717 (1.935–6.973) | 1.872 (1.670–2.269) |
| AHCI | Grow | 28.904 (7.275–40.400) | 6.995 (6.723–9.352) |
| VirtIO-blk | Shrink | 2.155 (1.924–2.402) | 6.772 (6.625–6.834) |
| VirtIO-blk | Grow | 8.531 (8.127–9.595) | 31.593 (30.793–34.785) |

The resize medians move in opposite directions across buses. Each timing
range covers a single boot, so this comparison leaves the between-boot
spread and the effect on end-to-end latency unresolved. All 12 completed
resize boots passed their contracts. These cover installer rollback, torn
commit recovery, clean fsck, explicit `fsync` and reboot verification of
the bytes, EOF and `EACCES` on a read-only descriptor. The host VFS tests
cover fragmented shrink and rollback after a short growth write. The 27
host storage tests cover read-ahead, bounds, DMA retirement and reset.

The first candidate VirtIO-blk setup timed out while copying the EFI
payload before HPET initialization. The serial log recorded `wait_ns=0`,
the reset and DMA release, followed by a failed rollback. A fresh scratch
disk passed the same setup with the same image. The candidate resize row
uses that completed attempt.

### Controller lock samples

The smoke profiler samples one in 31 lock acquisitions per guest CPU.
The AHCI probe covers the driver's disk-table lock, including its data
command and write flush. The VirtIO-blk probe covers the `vd0` lock and
its DMA submission and completion polling. Wait and hold use the local
TSC. A failed first acquisition counts as contended. Syscall timing
uses guest HPET and is reported separately.
[Profiler](../../kernel/src/ipc/profile.rs),
[Storage runner](../../tools/dunitfs_bench.py)

The candidate VirtIO-blk sequential run completed setup, both 2 MiB
write workloads, `fsync`, and byte-for-byte reboot readback. Across the
two 4 and 64 KiB write lanes, the median explicit `fsync` times were
2.529 ms and 2.462 ms. The controller samples below cover the complete
profile window, including warmups and metadata I/O. The read and write
phases ran on separate boots.

| Phase | Attempts | Samples | Contended | Mean wait (TSC) | Mean hold (TSC) | Max hold (TSC) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Write | 3,306 | 107 | 0 | 88.6 | 7,337,862 | 220,635,450 |
| Read | 3,264 | 106 | 0 | 84.5 | 123,905 | 415,555 |

The host checksum trials, guest timings, boot metadata and initial failed
setup are retained under `build/performance/finish/op8-storage/`. The
profiling table describes the CRC candidate before the smoke ordering
change. To reproduce the resize and profile runs on each saved image,
select fresh output directories.

```sh
out=build/performance/op8-crc-repro
for version in pre post; do
    iso="build/performance/finish/terminal-$version-crc.iso"
    for bus in ahci virtio; do
        taskset -c 0-5 python3 tools/dunitfs_bench.py --iso "$iso" --bus "$bus" \
            --accel kvm --cpus 4 --resize --output "$out/$version-$bus-resize"
        taskset -c 0-5 python3 tools/dunitfs_bench.py --iso "$iso" --bus "$bus" \
            --accel kvm --cpus 4 --profile --output "$out/$version-$bus-profile"
    done
done
```

### Installer timing, controller verification and format compatibility

The storage smoke runs after HPET and PIT initialization and before the
automatic mount. This lets the existing VirtIO completion check use an
elapsed-time deadline while the installer writes its payload. The revised
terminal image passed independent AHCI and VirtIO setup, write and reboot
readback sequences. Both setup logs show HPET initialization before the
installer's rollback and verification. The separate storage phases confirmed
clean fsck, exact data and file descriptor retirement.
[Boot ordering](../../kernel/src/drivers/mod.rs),
[AHCI results](../../build/performance/finish/installer-hpet-ahci/results.json),
[VirtIO results](../../build/performance/finish/installer-hpet-virtio/results.json)

| Backend | Write / read lock samples | Mean write / read hold (TSC) | Median explicit fsync at 4 / 64 KiB (ms) |
| --- | ---: | ---: | ---: |
| AHCI | 107 / 106 | 4,447,146 / 223,015 | 2.270 / 2.713 |
| VirtIO-blk | 107 / 106 | 4,216,603 / 121,346 | 1.976 / 1.888 |

Both sequential workloads sampled zero contended controller-lock acquisitions.
The read-ahead workload then verified patched bytes, zero leaked descriptors
and extent reuse on both backends. Under concurrent DunitFS writing and path
lookup, median MemFS overlap p99 was 11.35 µs on AHCI and 11.84 µs on VirtIO.
The three-client IPC reruns passed recorded checksums, RSS and cleanup with
profiling on and off. The 768-round-trip medians were 277.57 / 291.15 ms
for inline copies and 86.37 / 88.34 ms for fresh shared attachments.
[AHCI read-ahead](../../build/performance/finish/reference-readahead-ahci/results.json),
[VirtIO read-ahead](../../build/performance/finish/reference-readahead-virtio/results.json),
[AHCI overlap](../../build/performance/finish/reference-vfs-ahci/results.json),
[VirtIO overlap](../../build/performance/finish/reference-vfs-virtio/results.json),
[IPC](../../build/performance/finish/reference-ipc/results.json)

Cross-image boots verified the resize payload, EOF, read-only descriptor
and durable file hash in both directions. The byte-table kernel read a disk
written by the bit-at-a-time kernel. The bit-at-a-time kernel read a disk
written by the byte-table kernel. Both boots used copies of the AHCI disks
from the paired run.
[Old to new](../../build/performance/finish/cross-read-old-to-new/metadata.json),
[new to old](../../build/performance/finish/cross-read-new-to-old/metadata.json)

### Repeated cold-boot comparisons from one disk

One successful installer boot supplied the common disk snapshot. Every
timed boot started from a fresh copy of that snapshot. The CRC images
and controller configurations matched the earlier pair. Each operation
used three pairs per backend and alternated the order of the images.
All 24 Btrfs-backed measurement boots passed the functional contracts.
Values below are medians of the three per-boot medians, with the range
of boot medians in parentheses. Each boot contributed five timed trials
after warmup.

| Backend | Operation | Bit-at-a-time (ms) | Byte table (ms) |
| --- | --- | ---: | ---: |
| AHCI | Shrink | 2.006 (1.825–2.313) | 2.327 (2.222–17.330) |
| AHCI | Grow | 7.693 (7.085–9.290) | 9.235 (8.516–53.805) |
| VirtIO-blk | Shrink | 2.340 (2.143–6.057) | 2.909 (2.338–6.410) |
| VirtIO-blk | Grow | 8.555 (8.406–23.161) | 11.059 (9.666–30.061) |
| AHCI | Write 2 MiB, 4 KiB chunks | 518.18 (370.24–525.59) | 735.70 (541.56–892.08) |
| AHCI | Write 2 MiB, 64 KiB chunks | 35.15 (26.84–36.73) | 35.81 (35.12–46.21) |
| VirtIO-blk | Write 2 MiB, 4 KiB chunks | 841.67 (650.30–1,273.66) | 473.36 (465.15–477.46) |
| VirtIO-blk | Write 2 MiB, 64 KiB chunks | 58.36 (47.03–94.86) | 32.50 (27.20–32.73) |

For 4 KiB writes, median explicit fsync was 2.945 to 3.699 ms on AHCI
and 4.703 to 2.493 ms on VirtIO-blk. The repeated result retains an AHCI
small-write slowdown and a VirtIO-blk sequential gain on this host. The
resize results also retain slower candidate medians on Btrfs.
[Repeated resize](../../build/performance/finish/resize-repeated/results.json),
[repeated writes](../../build/performance/finish/sequential-repeated/results.json)

A separate control ran one pair per backend using the same seed on tmpfs.
AHCI shrink/grow medians were 0.543/1.770 ms before and 0.467/1.659 ms after.
VirtIO-blk medians were 0.301/0.760 ms before and 0.228/0.699 ms after.
Both tmpfs pairs gave lower candidate medians. The control has one
cold-boot observation per image and backend. The AHCI small-write
regression and the resize tails remain open on the persistent backing
store.
[Tmpfs control](../../build/performance/finish/resize-tmpfs/results.json)

### AHCI flush batching experiment

The Btrfs reference used three alternating pairs of cold KVM boots, four
vCPUs on host CPUs 0–5, and fresh copies of one installer disk. Both kernels
used the byte-table CRC, the same HAL objects and one terminal smoke initrd.
The candidate grouped zero-extension writes behind a final flush and set the
AHCI command-issue bit directly. Each boot measured five trials after warmup.
All six timing boots and both final-pair reboots passed the recovery, fsck,
`fsync`, EOF and byte-for-byte readback checks.
[Resize runs and metadata](../../build/performance/roadmap-next/op8-ahci/resize-series/results.json),
[control and polling pilot build](../../build/performance/roadmap-next/op8-ahci/build-pair.sh),
[batching candidate build](../../build/performance/roadmap-next/op8-ahci/build-staged.sh),
[paired runner](../../build/performance/roadmap-next/op8-ahci/run-pair.py)

| Operation | Per-write flush median and range (ms) | Batched flush median and range (ms) |
| --- | ---: | ---: |
| Shrink | 1.885 (1.883–2.321) | 5.080 (3.845–12.008) |
| Grow | 7.862 (7.689–8.859) | 11.328 (4.160–21.635) |

The code paths issue three writes and three ATA flushes for shrink, covering
the 40 KiB metadata slot and two superblocks. Grow issues twelve writes,
including one partial-tail update and eight DMA batches of zeroed sectors.
The candidate reduced grow from twelve flushes to five. The shrink timings
also increased with the same flush count. The branch discarded the batching
and command-issue changes after the repeated timing comparison. An earlier
one-pair pilot with an additional polling delay also took longer for both
sequential write sizes. The pilot passed all eight write and reboot checks.
[Polling pilot](../../build/performance/roadmap-next/op8-ahci/pilot/results.json)

One separate profiled pair measured the 2 MiB sequential workloads. The
timed trials after warmup overwrite the existing file, so each write in
that loop issues its own ATA flush. Both controller profiles recorded 3,306
acquisitions, 107 samples and zero sampled contention. The average wait and
hold times cover the entire profiled window in TSC cycles. Write and
explicit `fsync` duration are medians of five timed trials in each boot.
[Profiled writes and controller samples](../../build/performance/roadmap-next/op8-ahci/profile-pair/results.json)

| Image | 4 KiB write / fsync (ms) | 64 KiB write / fsync (ms) | Mean wait / hold (TSC) |
| --- | ---: | ---: | ---: |
| Per-write flush | 664.167 / 4.965 | 38.188 / 2.856 | 87.01 / 5,754,926 |
| Batched flush | 511.585 / 2.678 | 35.528 / 2.673 | 88.32 / 4,839,835 |

### ATA command timing for 4 KiB writes

To retain the aggregate QEMU controller accounting in a new comparison,
use the existing benchmark runner with `--block-stats`:

```sh
python3 tools/dunitfs_bench.py --iso "$ISO" --bus ahci --accel tcg \
  --cpus 4 --profile --block-stats --output "$OUT/ahci-qmp"
python3 tools/dunitfs_bench.py --iso "$ISO" --bus ahci --accel tcg \
  --cpus 4 --resize --block-stats --output "$OUT/ahci-resize-qmp"
```

Use a fresh output directory for each run. Keep `results.json` and the raw
`block-stats.json` snapshots in each timed `write/` and `read/` boot directory
(at the output root for `--readahead-disk`). The report subtracts the
before-command counters from the after-command counters for exactly the
scratch disk's QMP backend. It retains read/write bytes, read/write/flush
operation counts and time in nanoseconds, and failed/invalid operations. It
rejects missing counters, duplicate backend rows, changes in backend identity
and backwards counters. Do not use a run reporting errors as clean evidence.

The snapshots exclude boot I/O but include all terminal commands: fixture
compilation, both transfer sizes, warmup and the persistence command for a
sequential run. The controller accounting is not per-trial timing, wall time,
ATA dispatch-to-completion timing, or guest `fsync` time. Keep that guest
measurement and the optional lock/profile samples separately. The TCG recipe
above is a functional check, not a result on the pinned KVM reference.
Run the host checks with `python3 tools/test_dunitfs_bench_host.py`.

For **optional command attribution only**, add `--block-stats-command-windows`
with `--block-stats` and an already prepared `--iso` to a separate fresh
sequential or resize run (not with `--profile` or read-ahead). For example:

```sh
python3 tools/dunitfs_bench.py --iso "$ISO" --bus ahci --accel tcg \
  --cpus 4 --resize --block-stats --block-stats-command-windows \
  --output "$OUT/ahci-resize-command-accounting"
```

The write and reboot-read boots bracket compiler, benchmark, and persistence
commands separately, before typing each command through completion and serial
settle. Only one bounded passive serial-marker wait is allowed per declared
command. Setup is not measured. Keep `result.json`, full serial, raw
`block-stats.json`, and `results.json`. A failed capture retains available raw
windows as `not-complete`, never as a valid report. Even after all snapshots
arrive, a nonzero emulator exit makes the diagnostic command fail. The report
requires a verified boot and marker check and exactly one expected successful executable
return in each command scope. It requires one stable scratch backend with an unambiguous
nonempty node name and frontend (`qdev`) in every snapshot. It subtracts the
three disjoint windows from the aggregate and reports unattributed gaps. Failed
and invalid operations remain visible per window and in the aggregate; a run
with such operations is not clean. Counters describe backend activity during
those windows, not exclusive ownership by the command or individual trials.

The extra QMP queries can perturb execution. The diagnostic summary omits
sequential/resize timing summaries; keep raw timing records for context only.
This mode does not disaggregate 4 and 64 KiB trials, change durability or cache
policy, replace separate timing runs, or close the Btrfs AHCI gate.

#### AHCI TCG command-window qualification

On 23 December 2026 UTC, one diagnostic ran the original setup, write and
reboot-read boots using QEMU 10.0.13 (BIOS/Q35, TCG, four online guest CPUs,
512 MiB, QMP stdio). The boot-smoke Terminal ISO was the existing historical
`eedb7c9198e5531dbda0444e3929d3c237a06b01` donor, not a current stock
rebuild. Its exact 350,314,496-byte ISO had SHA-256
`ba965f1e5de20af3eab05ec709895f5b10ac270b69c1e7c65f4cae2e2f54354a`
before and after. The packed C resize fixture matched the unchanged source.

Setup installed onto one fresh disposable 256 MiB raw virtual AHCI disk,
verified the intentional rollback and clean install, and mounted `sda`
at `/persist`. Setup had no command accounting. The same scratch disk was
used for both workload boots. Write verified six shrink/zero-extension/`fsync`
trials; reboot-read verified the resulting bytes and read-only file-descriptor
behavior. The separate persistence app wrote and verified 131,072 bytes with
hash `b4c071280fb62325`. All six scoped commands returned zero, and the raw
serial contains the clean VFS records and clean `fsck.dunit` witnesses.

Each workload boot supplied eight snapshots: aggregate endpoints and two
snapshots for each of three commands. The single scratch backend was
`ide0-hd0`, frontend `/machine/unattached/device[18]`. Its QEMU node was
`#block369` during write and `#block359` after reboot; identity was stable
within each boot, not presumed across separate QEMU processes. The CD row
was not counted. No operations in these aggregates were failed, invalid, or
unattributed.

| Boot / command window | Reads | Writes | Flushes | Read bytes | Written bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| Write / fixture compiler | 0 | 0 | 0 | 0 | 0 |
| Write / `resize-write` | 354 | 297 | 297 | 22,026,240 | 16,370,688 |
| Write / persistence write | 0 | 137 | 137 | 0 | 232,448 |
| **Write aggregate** | **354** | **434** | **434** | **22,026,240** | **16,603,136** |
| Reboot-read / fixture compiler | 0 | 0 | 0 | 0 | 0 |
| Reboot-read / `resize-read` | 33 | 0 | 0 | 2,097,152 | 0 |
| Reboot-read / persistence verify | 128 | 0 | 0 | 131,072 | 0 |
| **Reboot-read aggregate** | **161** | **0** | **0** | **2,228,224** | **0** |

The host controls separately passed 25 mock-only candidate tests and 12
unchanged legacy tests. The retained raw native archive SHA-256 is
`9b243333565857a196e3d54534a05d6e95bc2366cb9afe8709fec19f87ce4cfa`;
its aggregate/command verifier result SHA-256 is
`05f49f1fc86ad21188784e108072534bcbd3141187bc3268d517da338bf0a64f`.
This verifies command-window accounting only, not ownership of activity,
latency, a performance gain, KVM, physical hardware, or the remaining OP8
AHCI/Btrfs work. Existing durability policy and storage defaults are unchanged.

On 22 December 2026 a disposable AHCI TCG resize smoke completed setup,
write and reboot-read with six resize trials and no failed or invalid
operations. The write command window recorded 434 writes and 434 flushes
(285,777,116 ns aggregate QMP flush time); the reboot-read window recorded
161 reads and no writes or flushes. These are aggregate controller counters,
not evidence of an AHCI latency improvement or a hardware performance claim.

One diagnostic boot reused the per-write-flush ISO and a fresh copy of the
installer seed on Btrfs. The 4-vCPU KVM guest used host CPUs 0–5 and QEMU
11.1.4 with its default writeback cache. The trace matched each 4 KiB
`WRITE DMA EXT` to its raw-backend request and the following
`FLUSH CACHE EXT` on SATA port 0. Five 512-write trials after warmup
repeated the same contiguous disk range. The start and end events bracket
QEMU IDE dispatch and AHCI completion, using microsecond host log
timestamps with tracing enabled.
[Runner](../../build/performance/roadmap-next/op8-ahci/ata-trace.py),
[summary and guest timing](../../build/performance/roadmap-next/op8-ahci/ata-trace-4k/summary.json),
[raw trace](../../build/performance/roadmap-next/op8-ahci/ata-trace-4k/ata.log)

| ATA command | Median (µs) | p95 (µs) | p99 (µs) | Sum (ms) |
| --- | ---: | ---: | ---: | ---: |
| `WRITE DMA EXT` | 44 | 60 | 94 | 124.171 |
| `FLUSH CACHE EXT` | 1,044.5 | 2,623 | 3,489 | 3,363.228 |

Flush consumed 96.44% of the measured command time in those 2,560 write
pairs. QMP snapshots bracketed the full benchmark command, which includes
both chunk sizes, warmup, metadata writes and explicit `fsync`. The trace
and `query-blockstats` each counted 3,306 writes and 3,306 flushes. For
that full window the trace sums were 200.068 ms for writes and 4,011.634 ms
for flushes. QMP's device accounting reported 132.055 ms and 3,982.811 ms
with zero failed operations. The timing describes the emulated controller
and its raw Btrfs-backed disk in this diagnostic boot.
[QMP snapshots](../../build/performance/roadmap-next/op8-ahci/ata-trace-4k/blockstats.json),
[QEMU block statistics](https://github.com/qemu/qemu/blob/v11.1.4/qapi/block-core.json#L1045-L1061)

The QEMU 11.1.4 IDE model clears the `IDENTIFY` FUA capability bit and
rejects `WRITE DMA FUA EXT`. With the virtual write cache disabled QEMU
adds FUA to each backend write request, and the raw pthread path enters
the block flush code from within the write. A hardware FUA comparison
requires a SATA disk that advertises the command.
[IDE identify](https://github.com/qemu/qemu/blob/v11.1.4/hw/ide/core.c#L187-L205),
[ATA command handling](https://github.com/qemu/qemu/blob/v11.1.4/hw/ide/core.c#L2096-L2185),
[write cache policy](https://github.com/qemu/qemu/blob/v11.1.4/block/block-backend.c#L1435-L1447),
[raw write](https://github.com/qemu/qemu/blob/v11.1.4/block/file-posix.c#L2625-L2631)

### AHCI write-cache control on Btrfs

Two alternating pairs changed the QEMU cache mode between writeback and
writethrough. They used the same terminal ISO, Btrfs reflink seed, host page
cache, threaded AIO and guest flushes. Each boot recorded 3,306 writes and
3,306 flushes with zero failed operations. With writethrough, FUA reached the
file backend on all writes. Both final-pair readback boots verified the
files byte for byte and passed fsck.
[Cache control and raw results](../../build/performance/roadmap-dec10/op8/cache-pair/series.json)

| Metric | Writeback range | Writethrough range |
| --- | ---: | ---: |
| 4 KiB DMA write median (µs) | 38–40 | 39–40 |
| Explicit ATA flush median (µs) | 697.5–1,598.5 | 1,371.5–1,544 |
| Guest 2 MiB write in 4 KiB chunks (ms) | 629.176–1,696.034 | 995.077–1,007.330 |
| Guest explicit fsync (ms) | 3.424–6.867 | 3.926–4.786 |

The explicit ATA flush accounted for 96.7–99.1% of the combined command
time in all four trace runs. The guest write effect changed sign across
boot orders. The trace measures QEMU command dispatch through completion.
QEMU's block layer can coalesce flushes when the write generation already
matches its flushed generation. The 4 KiB AHCI timing remains open.
[QEMU write generation](https://github.com/qemu/qemu/blob/v11.1.4/block/io.c#L2033-L2042),
[QEMU flush path](https://github.com/qemu/qemu/blob/v11.1.4/block/io.c#L3051-L3086)

### Contiguous EOF write on file growth

When growth starts inside a sector and the zero extension is physically
contiguous, DunitFS includes the preserved EOF prefix in the first write
of up to 64 KiB. The reference growth issues eight data writes and flushes
where it previously issued nine. Each batch is durable before success.
Metadata still uses the existing slot and superblock sequence.

Three alternating pairs used one installer seed on Btrfs and terminal
ISOs with identical initrds. All six timing boots and both final-pair
reboots passed the existing byte, EOF, fsync and fsck checks. Values are
medians of three boot medians, with the boot ranges in parentheses.

| Operation | Control (ms) | Contiguous EOF write (ms) |
| --- | ---: | ---: |
| Grow | 11.177 (9.109–32.252) | 7.866 (7.815–10.248) |
| Shrink | 2.298 (2.279–7.272) | 2.257 (2.008–2.536) |

Growth was faster in each pair. Shrink uses the same write path in both
images, and its dispersion shows the variability of the Btrfs reference.
The host regression checks a short write on the next DMA batch, allocation
rollback and exact bytes after a subsequent successful grow.
[Resize pairs and reboot records](../../build/performance/roadmap-dec10/op8/resize-paired/results.json)

The candidate also passed setup, resize and reboot readback on VirtIO-blk
through the same DunitFS fixture.
[VirtIO-blk results](../../build/performance/roadmap-dec10/op8/virtio-resize/results.json)

### AHCI file CoW control on Btrfs

Three alternating KVM pairs used the same terminal ISO from the contiguous
EOF experiment, the same 256 MiB seed and four guest vCPUs on host CPUs 0–5.
Each raw image was a dense, unshared copy with compression disabled. The
NOCOW copies additionally had `+C` set before the seed was written, which
also disables Btrfs data checksums. QEMU used writeback caching and threaded
AIO for both variants. Values are medians of three boot medians, with the
boot ranges in parentheses.

| Operation | CoW (ms) | NOCOW (ms) |
| --- | ---: | ---: |
| 2 MiB write, 4 KiB chunks | 794.516 (687.115–827.700) | 808.260 (604.015–812.853) |
| Explicit `fsync` after 4 KiB writes | 4.609 (4.044–5.528) | 4.549 (3.666–5.400) |
| 2 MiB write, 64 KiB chunks | 64.728 (62.098–67.332) | 53.023 (42.912–75.708) |
| Shrink | 5.107 (4.754–6.163) | 4.066 (3.389–4.434) |
| Grow | 21.703 (20.595–25.193) | 18.068 (16.745–20.012) |

Shrink and grow took less time with NOCOW in all three pairs. For 4 KiB writes
the direction changed across pairs. QMP recorded 3,306 writes and 3,306 flushes
per sequential command and 297 of each per resize command, including warmup and
metadata, with zero failed operations. Both final-pair reboots verified the
saved bytes, EOF and clean fsck. The 4 KiB timing gate remains open.
[Paired results and QMP counters](../../build/roadmap-ahci-btrfs/three-pairs/series.json)
