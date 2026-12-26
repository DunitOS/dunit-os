# Modern-only VirtIO PCI block via bounded PCI_CFG — 2026-12-26

Scope: x86-64 QEMU q35, SeaBIOS/OVMF, TCG, 512 MiB, four vCPUs. This is a
private terminal fixture, not a release image, ARM platform/DMA qualification,
physical storage result, installed-boot result or performance benchmark.

## Reproduced defect and correction

With the previous kernel, a QEMU `virtio-blk-pci,disable-legacy=on,
disable-modern=off,addr=05.0` attachment reported PCI ID `1af4:1042` (external
QMP read at 00:05.0), but the native driver recognized only legacy `1af4:1001`.
The real terminal `blkread vd0 0` returned `device not found`; no `vd0` was
registered. This is a previously missing device path, not a timing failure.

The new exact modern-only path uses the standard VirtIO PCI_CFG indirect
window instead of probing, sizing or CPU-mapping a BAR. PCI discovery walks
bounded capability headers without accessing selector/data. The owning driver
executes each validated 1/2/4-byte range-local transaction under the existing
PCI configuration lock. The transaction verifies the device identity, type-5
header, aligned extent, exact BAR/offset/width selector readback, then accesses
only its data window. A known vendor-specific capability body cannot be treated
as another generic PCI header. This is precisely the alternative access
mechanism in [OASIS VirtIO 1.2 §4.1.4.9](https://docs.oasis-open.org/virtio/virtio/v1.2/virtio-v1.2.html#x1-1010009).

The modern polling owner masks INTx and independently disables inherited bus
mastering before bounded reset, selects VERSION_1 plus supported RO/cache
features, verifies FEATURES_OK and queue0 selection/size/notification extent.
For writable devices offering both CONFIG_WCE and FLUSH, it verifies
write-through before and after DRIVER_OK and exposes explicit FLUSH; no
uncontrolled writeback is negotiated. Capacity is read with generation
stability checks. All private queue/data pages are retained before any physical
pointer is published. Pointer halves, queue enable, PCI command and DRIVER_OK
are checked; an uncertain setup cannot recycle these pages. Successful
completion must name the outstanding chain and have exactly the request's
writable byte count, including status. Dynamic config or ownership loss fails
the entire device; no partial successful read or silent retry. On failure,
retirement requires an independently checked BME-off, reset/status zero,
queue disabled, all six address words zero, ISR acknowledged and sanitized PCI
command restoration. Incomplete confirmation permanently quarantines the
pages. No app, kernel ABI, permissions, filesystem or partition format changes.
The previous legacy selection takes precedence; allocation mechanics are shared
without altering legacy negotiation or I/O behavior.

## Exact native results

QEMU 10.0.13 (Debian 1:10.0.13+ds-0+deb13u1). ELF SHA-256
`2d9cd43cf0be0bca8c953bde17facf79c7f074a65e01a13b95e5ba15a22e5374`;
private ISO SHA-256
`817843a2a35a0e4c58212d841b8f97ba67cdf815181ffeb169363f1ad4214c72`.
The production x86 kernel was built warning-free with repository flags.

All five lanes used independent freshly created 16-MiB raw disks, with distinct
seed sectors 0, 76, 77 and 78. They reached actual terminal readiness and read
sector 0 through the real driver. QMP verified the PCI identity and live
command. QEMU trace events were enabled with the actual guest stopped **after**
terminal readiness, not during the pre-kernel firmware scan. (SeaBIOS was
observed doing a same-byte sector-zero write in an initial full trace. That
firmware operation is explicitly not attributed to Green Tea.) Each lane
checked the complete 16-MiB backing-image byte sequence, not merely a guest
success log. The writable expected image changes only sector 77, with the
exact production terminal pattern. Every traced request completed status zero.

| Firmware/device | Live PCI command | Actual runtime reads | Actual runtime writes | Whole-disk bytes |
|---|---|---|---|---|
| BIOS modern 1042 | `0507` | 0, 77 | 77 | exact expected target-only change |
| UEFI modern 1042 | `0407` | 0, 77 | 77 | exact expected target-only change |
| UEFI modern 1042 RO | `0407` | 0, 77 | none | unchanged, write refused |
| BIOS legacy 1001 | `0107` | 0, 77 | 77 | exact expected target-only change |
| BIOS modern 1042, injected BME loss | `0507` → `0503` → `0103` | 0 only | none | unchanged, no retried I/O |

Both modern RW boots negotiated 1024-entry split queues and write-through +
explicit FLUSH capability; the RO lane advertised mode=ro and no negotiated
writeback. The three writable positive lanes checked a read at capacity
returned out-of-range. For the failure lane, QMP paused the **disposable virtual
machine**, verified 1042 and command 0507, cleared only the bus-master bit,
read back 0503 and resumed. `blkwrite` and subsequent `blkread` returned I/O
error; the driver reported `disk offline; reset complete; DMA released` only
after all reset/queue pointer/PCI retirement checks. External QMP then read
0103, proving mastering stayed off, and the backing bytes and device trace
proved no target write or retry. This is an actual recoverable device-loss
witness; stuck-selector/partial-pointer/failed-reset cases are host models.

Initial/unchanged SHA-256:
`e15cc4cc138c5d022bb426e8deee3ea22b31d88f8ff61d8d6429b8b6665a3758`.
Expected/observed RW SHA-256:
`599ae740609e5fa635d2b240da76034d58f83c4881aac71d5b78879595761fd5`.

## Reproduction and limits

`tools/test_virtio_modern_blk.py --iso <validated terminal ISO> --workdir <new directory>`
uses only the repository `qemu_test.py` harness. It creates fresh regular files,
checks PCI identity, actual post-readiness device trace, native terminal output,
complete backing bytes and external BME loss/retirement. It records per-lane
JSON plus traces and serial logs. The 58 actual storage/PCI host tests (including
new independent natural-width device/ring model and old drivers) and 9 shared
capability-decoder host tests also passed. Host faults prove ignored selector,
FEATURES_OK/WRITEBACK refusal, live MSI and malformed cap refusal, partial
queue publication with failed reset quarantine, short successful completion,
actual multi-page buffer shape, config-generation and bus-master loss, plus
no generic scanner read into a known PCI_CFG data field.

The five native raw-sector lanes do not independently issue a filesystem
FLUSH; the host model checks the exact explicit FLUSH request descriptor and
status. No physical persistence/power-loss or installed boot is asserted by
these lanes. Noncoherent ARM DMA, modern net/GPU, multiqueue/packed rings,
IOMMU/ACCESS_PLATFORM and CPU-mapped BAR ownership remain outside this result.
