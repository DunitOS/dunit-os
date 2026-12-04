# OP8 heap, page cache and MemFS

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
contention in a fixed host workload. Guest elapsed time, mixed-size
fragmentation, hardware cache counters, and RSS remain unmeasured.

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
traversal, the memory footprint of the indexes, IPC copying and block I/O
performance remain unmeasured in this series.
