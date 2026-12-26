# Modern VirtIO PCI transport boundary

The bootstrap now discovers modern VirtIO PCI capabilities without claiming a
device. PCI config-space BAR values establish a base and type, but do not
establish aperture size; a host bridge `ranges` property describes the bridge,
not a device's individual BAR. The read-only ARM64 ECAM path therefore reports
*window candidates*, not mappable registers. No PCI command, BAR, device status,
queue or feature register is written by discovery.

The QEMU virt FDTs used for the native GICv2 and GICv3 qualification include a
`pci-host-ecam-generic` host with `reg`, `ranges` and `bus-range`, no PCI
endpoint children and no `assigned-addresses` property. The existing x86
`pci::read_bar_info` is not a read-only query: it disables decoding, writes
ones to BAR registers to discover their mask, then restores them and the
command register. The x86 GPU already uses that established claim path.
The ARM path cannot safely infer a length from a capability extent, an adjacent
BAR, the bridge window end or an apparent gap. There is no verified read-only
firmware aperture source for those ARM QEMU devices.

## Preconditions for a real transport

A direct MMIO/PIO device-owner implementation must establish these stages in
order. The standard indirect PCI_CFG route below avoids mapping or sizing a
host BAR, but still requires the same device identity, feature, DMA publication
and retirement checks:

1. Acquire exclusive ownership of the exact PCI function and a trusted,
   checked resource description; verify current identity, BAR type/base and
   firmware resource length. A future endpoint resource description
   (`assigned-addresses` with validated PCI BDF/BAR register identity,
   address space and translation, or an equivalent platform resource
   interface) must be checked against ECAM and the host window. Otherwise
   fail closed, or obtain authorization for standard quiesced BAR sizing
   under an exclusive PCI claim. Do not query arbitrary physical addresses
   or treat `PCI_CFG` capability data as harmless metadata.
2. Validate every selected common, notify, ISR and optional device config
   range against the actual BAR aperture, checked physical arithmetic and
   reserved/MMIO ownership. Validate naturally aligned register widths, no
   aliasing with RAM, ECAM, firmware, other live devices or framebuffer.
   Reserve and map only approved pages as kernel-only Device memory.
3. Establish reset and DMA ownership. Disable unsafe interrupt delivery and
   bus mastering as required by the owning platform. Reset with a bounded
   poll for status zero. Write ACKNOWLEDGE then DRIVER; read feature banks,
   require VERSION_1, select only explicitly implemented feature bits
   supported by the device; write both accepted feature banks,
   set FEATURES_OK and read it back. Reject NEEDS_RESET, FAILED,
   all-ones or refused feature acknowledgement. Do not silently downgrade
   modern or negotiate packed queues, EVENT_IDX, notification data,
   ACCESS_PLATFORM or indirect descriptors without their implementation.
4. For each required queue, verify index against the reported queue count,
   select a nonzero power-of-two size within driver cap, verify reset/disabled
   state, allocate private zeroed DMA memory with exact checked address
   ranges, verify the platform DMA address translation and coherency/cache
   contract. Use the shared split-ring layout (descriptors, available, used).
   Device notification is bounded by the validated notify range, including
   checked `queue_notify_off * notify_off_multiplier` plus the negotiated
   notification width. Set addresses and queue enable only after ownership
   and visibility are established. Set DRIVER_OK only after every required
   queue is ready. Platform DMA synchronization cannot be inferred from
   CPU atomics or a QEMU success.
5. The driver owns descriptor chains, buffer lengths and the local counter
   state. Check completion progress against outstanding chains, the returned
   head against allocated/posted ownership and length against writable
   buffers before reading anything. Apply device/transport publication
   barriers and cache maintenance per platform. Never unmap/release a
   published buffer until a verified reset and DMA-quiescence contract
   permits it; quarantine on uncertain ownership.

These remain gates for direct mapping and future ARM DMA transport, not evidence
of working ARM VirtIO GPU/storage. No host aperture may be inferred from
capability extent alone.

## Shared split rings available now

`kernel/src/drivers/virtio_split_ring.rs` validates the split-ring allocation
and 16-bit wrapping indices; it retains the existing legacy 4 KiB used-ring
padding (also permitted for modern queues), including the reserved EVENT_IDX
fields. It checks CPU-address extent, descriptor head, queue fullness and used
progress before accesses. Volatile little-endian writes, release publication,
acquire completion and a separate notification barrier replace duplicated
arithmetic in the x86 VirtIO block, entropy, network and GPU queues. Device
ownership, reset/quarantine, descriptor/buffer bounds and actual notifications
stay with their existing drivers. No new DMA or configuration access has been
added to ARM.

The native ARM witness runs the production helper in ordinary owned heap RAM,
with CPU-written used entries. It exercises counter wrap, invalid progress and
head rejection, and untouched descriptor/guard bytes. This witnesses the same
Rust implementation on AArch64, not DMA coherency or a functional device.
The standalone host test checks the legacy layout for every supported
power-of-two queue size, invalid extents, full/wrapping indices and negative
completions; existing driver fixtures exercise the refactored ownership paths.

Protocol references: [OASIS VirtIO 1.2](https://docs.oasis-open.org/virtio/virtio/v1.2/cs01/virtio-v1.2-cs01.html)
§2.1, §2.7 and §4.1.

## Verification scope

A QEMU TCG dual-image run exercised the ARM CPU-memory witness and both
read-only modern PCI capability sets. The x86 UEFI guest selected its existing
VirtIO GPU scanout backend and read the exact payload from a read-only legacy
VirtIO block fixture with unchanged backing-image SHA-256. At the split-ring migration checkpoint, the legacy RNG startup was not
qualified: the same transitional RNG attachment on the pre-refactor baseline
also reported initialization failure.

The subsequent RNG-specific correction diagnosed QEMU's fixed legacy
1024-entry queue (28,678 bytes: eight pages, not seven), previously rejected
by an arbitrary 256-entry cap. The driver now checks the actual allocation
against its existing eight-page budget, claims only the legacy PCI ID,
quiesces inherited DMA before existing x86 BAR sizing, verifies reset/status,
PFN/command publication and accepts no optional features. Actual positive
used completions must name the outstanding descriptor and report
1..requested bytes. The initial 64-byte read must complete before readiness;
under strict [entropy readiness](entropy-readiness.md), an incomplete initial
request is wiped and never establishes trusted seed readiness.

Native QEMU x86 UEFI completed the 1024-entry queue and returned 64 bytes.
A separate SeaBIOS boot with the same image and a device limited to one byte
per long period reached completion timeout, verified reset/PFN zero/bus
master disabled, retired the DMA allocations, and reported initial_bytes=1B
without advertising readiness. OVMF did not reach the guest with that
extreme rate limit, so the negative kernel test deliberately uses BIOS.
The host fixture uses exact deterministic device-written payloads and
verifies short valid completions, invalid IDs/lengths/index progress,
allocation/publication failures, and uncertain reset or bus-master stop
quarantine. Native readiness witnesses actual device delivery, not a
statistical entropy-quality or physical-device certification. No ARM RNG
transport or new ARM DMA is claimed.

## Modern-only x86 block through PCI_CFG

The x86 block owner supports the exact non-transitional PCI ID 1af4:1042 via
VirtIO 1.2 §4.1.4.9. It requires the standard vendor PCI_CFG capability;
read-only discovery records its position, never reads its mutable selector or
data. Every access is confined to a decoded common, notify, ISR or block device
configuration region, using an aligned 1/2/4-byte access. The PCI config lock
spans selector writes, exact readback and the natural-width data transaction.
The device itself interprets this window relative to its BAR; **no CPU MMIO
mapping, BAR sizing, physical address guess or decode relocation is performed**.
The older direct MMIO requirements remain unchanged for drivers that use them.

The device owner requires message interrupts disabled, masks INTx and disables
inherited PCI bus mastering before reset. It negotiates VERSION_1 plus only
supported block features, verifies FEATURES_OK, disables uncontrolled writeback,
checks capacity generation, queue size, notify extent and all queue addresses.
The queue and payload pages remain private before publication; only after those
checks and queue enable can bus mastering and DRIVER_OK be enabled. Completion
validates exact successful used length and status, and rejects configuration
or ownership loss. Any failed claim/transfer retires published pages only after
verified reset, master-off, disabled queue, cleared pointer readback and checked
sanitized PCI command restoration; otherwise it quarantines the pages.

The existing legacy block selection takes precedence and its implementation is
unchanged. This is a conservative polled fallback/bring-up path, not a direct
MMIO performance claim, multiqueue, modern GPU, ACCESS_PLATFORM/IOMMU,
non-coherent DMA, or ARM device support. See [native verification](../verification/virtio-modern-blk-2026-12-26.md).

## Shared modern polled owner and modern-only x86 network

The checked owner in `kernel/src/drivers/virtio_modern_pci.rs` centralizes
PCI_CFG claim, reset, VERSION_1 feature acknowledgement, queue selection,
notification extent, pointer/enable verification and retirement for the x86
block and network drivers. Device-specific configuration and DMA allocations
remain in their owners. Each selected queue's size and notification binding
are rechecked before the first physical pointer is written; the interrupt
admission and generic PCI cap scan both reject known vendor-capability body
links without reading indirect data as another header. The shared primitive
still does not map a host BAR or grant user access to PCI/DMA.

The polled network owner recognizes exact modern-only PCI ID 1af4:1041,
standard network class/programming interface and modern revision >= 1. It
requires VERSION_1, MAC, and only optionally link STATUS. It does not negotiate
mergeable receive buffers, checksum/GSO offloads, multiqueue, promiscuity or
other control-queue features. The two existing split queues use the modern
12-byte network header (legacy remains 10 bytes without MRG_RXBUF), separate
header and packet descriptors, existing frame size, rights and completion
checks. A generation-stable MAC snapshot protects session identity; link
changes are supported, unexpected changed MAC/transport ownership fails the
session. No application or protocol-policy change is involved.

On loss or malformed completion, packet submissions fail immediately and
bus mastering is disabled, without recycling published backing. Only verified
whole-device reset, disabled required queues, all six physical address words
zero per queue, ISR acknowledgement and sanitized PCI command restoration permit
retirement. A new supervised owner may claim only after successful retirement;
uncertain ownership permanently quarantines old DMA. Native QEMU BIOS/UEFI
wire exchange, supervised restart and independent external pointer readback,
legacy regression and actual BME-loss/revocation are recorded in
[the modern network verification](../verification/virtio-modern-net-2026-12-26.md).

## Modern-only x86 entropy device

The polled RNG owner now selects legacy 1af4:1005 when present, otherwise
modern-only 1af4:1044 through the same bounded PCI_CFG owner. VirtIO entropy
has no device-specific configuration structure; the shared owner permits an
absent device capability only when the exact driver requires zero config bytes.
Block/network require their previous nonzero extent and still fail closed
when no such capability exists. The entropy owner does not access device
configuration, negotiate optional feature bits, enable interrupts, or grant
any new application/DMA permission.

The 1024-entry fixed QEMU split queue fits the existing eight-page budget.
Private ring and data pages are retained before any physical pointer is
published; the same VERSION_1/queue binding/readback and BME/DRIVER_OK checks
apply. The entropy driver accepts only actual positive, bounded completions
of its own outstanding writable descriptor, copies that exact prefix, erases
the private request buffer, and advertises availability only once the initial
64 bytes were truly delivered. Short valid completions accumulate; timeout,
invalid lengths/identity/index and lost PCI ownership return no fabricated
bytes and prevent reclaims. Published pages are erased/released only after
verified reset, master-off, disabled queue and address readback, otherwise
quarantined. See [native RNG verification](../verification/virtio-modern-rng-2026-12-26.md).
