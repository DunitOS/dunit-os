# Modern-only VirtIO PCI network — 2026-12-26

Scope: private x86-64 QEMU q35, SeaBIOS/OVMF, TCG, 512 MiB, four vCPUs. No
physical NIC, installed desktop, ARM DMA, IOMMU/ACCESS_PLATFORM, multiqueue,
checksum/GSO offload, or performance qualification.

## Reproduced defect and implementation

Before this change the real modern-only `virtio-net-pci,disable-legacy=on,
disable-modern=off,addr=02.0` attachment was externally verified at PCI
00:02.0 (`10411af4`), but native serial showed `kind=unknown`, `error=unsupported`,
`supported=0` and `mac-ready=0`. There was no packet node. The first attempted
implementation then classified it but rejected revision 1 because the legacy
revision-0 precheck used the low configuration-class DWORD byte as if it were
the programming interface. Native probe refusal and the exact QEMU
[v10.0.13 VirtIO PCI source](https://github.com/qemu/qemu/blob/v10.0.13/hw/virtio/virtio-pci.c)
showed that non-transitional devices have revision 1. The modern path now checks
revision >= 1, the actual programming-interface byte, network class/subclass,
exact device ID 1041 and negotiated VERSION_1. The host model was corrected to
match actual revision 1 rather than weakening a native check.

The previously qualified block owner has been split into an internal common
`virtio_modern_pci::Owner` and the existing device-specific block policy. The
common owner contains bounded standard PCI_CFG claim, exact live selector
readbacks, feature acknowledgement, queue select/size/notification binding,
physical pointer/enable verification and reset retirement. No direct BAR map,
size probe or physical address guess is introduced. Generic interrupt
admission and discovery both reject known vendor capability body links and
short malformed VirtIO PCI_CFG capabilities; indirect data is not read as a
header. The device-specific network owner negotiates only MAC and optionally
STATUS, with VERSION_1. It keeps two private split queues, the existing
polled packet interface, typed EPIPE/HANGUP revocation and narrowed network
capabilities unchanged. The modern header is **12 bytes** (including the
reserved/unnegotiated num_buffers field); legacy remains 10 bytes. This is the
wire distinction in [VirtIO 1.2 §5.1.6](https://docs.oasis-open.org/virtio/virtio/v1.2/virtio-v1.2.html).
No MRG_RXBUF, GSO, checksum offload, packed or control queue is negotiated.
Stable configuration generation snapshots allow link-state changes but reject
an unexpected MAC identity change. Completion and frame length checks are
shared with the legacy path; neither failed nor duplicated chains are reused.

The controller publishes each owned DMA allocation before any pointer is
visible, masks inherited bus mastering and interrupts before reset, verifies
both bindings and all pointer halves before enabling the queues and BME, and
requires DRIVER_OK readback. A failed runtime ownership/configuration check
revokes the packet session immediately (without pretending an RX/TX completed),
retains DMA and independently disables BME. Retirement requires verified status
zero, both queues disabled, six address words zero each, ISR acknowledgement
and exact sanitized PCI command restoration, otherwise allocations quarantine.
The ordinary CPU-only pending RX backlog is not confused with published DMA.

## Native proof

QEMU 10.0.13 Debian, production x86 ELF SHA-256
`fb082f85d9af87cacbe688aca08e0eef19b1b7928d086a9a513006f177e8df6c`;
private native network ISO SHA-256
`6417d868d8214f530b827e9fb285e0955c2842391eed212cd95ae324fec4be6a`.
The actual production kernel build was warning-free.

- BIOS and UEFI **modern-only** both passed the complete independent local
  Ethernet peer: 40 guest packets, 2674 bytes, 46 responses, no errors; ARP,
  ICMPv4, UDP, TCP and DNS, distinct guest identifiers [3,5], 2 TCP DNS rounds,
  4 passive streams and 14 passive packets. Real native fixture validates
  rights attenuation, nested child authority refusal, bad buffers, retransmit,
  negative DNS cache and TCP multiplexing, process exit code 7, supervised
  fresh session, and stale queue EPIPE/HANGUP. Two native reset/retirement
  reports per lane follow the actual DMA lifetime.
- BIOS **legacy-only** passed the same complete peer and original ownership
  markers, with unchanged frame/rights policy.
- BIOS **modern BME-loss** used a private isolated QEMU hub port (no protocol
  peer). Paused exact NIC PCI ID 1041, external QMP checked command `0507`,
  cleared only BME and read back `0503`; on resume native driver reported
  `modern transport ownership/config lost; session failed, DMA retained`,
  verified reset/queue pointer clear then retired the pages. Native packet
  service exited code 1, supervised restart acquired fresh queues; without
  a peer that second queue also failed/retired and the configured restart
  budget exhausted. No success peer result is asserted for this lane.

An **independent external device readback** strengthens both positive modern
lanes and the fault lane. After the last owner retires and no fresh session is
pending, QMP pauses the disposable VM, verifies exact PCI device, command
`0103` BIOS/fault or `0003` UEFI (BME clear), and the actual standard QEMU
common/PCI_CFG capability metadata. Only then it changes the device-local
PCI_CFG selector and queue_select, not addresses or queue enable. Each selector
write is read back, then natural-width actual common registers are read: status
0, both selected queue_enable values 0, and all 12 queue desc/driver/device
address DWORDs zero. There were 59 exact QMP reply checks in each positive
modern lane and 62 in the BME-loss lane. This is actual native device reset and
pointer state, not just a serial claim. Legacy did not run modern CFG tests.

## Host tests and reproduction

62 native-logic host network tests (including 16 legacy/modern VirtIO-net
and the new natural-width modern fixture), 6 QEMU harness host tests, 58
storage/PCI host tests and 9 strict shared capability host tests passed. New
negative cases cover actual 12-byte RX/TX headers, partial second queue pointer
publication with failed reset, no DMA allocation when MSI/binding/feature
confirmation fails, dynamic link versus changed MAC, external BME loss, and
no generic MSI-list access into known PCI_CFG data. The common block owner was
also requalified independently (see block regression proof below).

Use the existing private ELF and `tools/prepare_net_virtio_claim_fixture.py`
to pack the native network test ISO. `tools/prepare_modern_net_qmp_markers.py`
creates fresh marker JSON for `--mode bios|uefi|fault`; pass this file to
`tools/qemu_test.py` with `--net-nic-model virtio-net-pci-modern` for the two
peer lanes (and `--uefi` for OVMF). The fault lane instead attaches the exact
virtual NIC to an isolated hub with `--qemu-arg=-nic --qemu-arg=none
--qemu-arg=-netdev --qemu-arg=hubport,id=isolated,hubid=9 --qemu-arg=-device
--qemu-arg=virtio-net-pci,netdev=isolated,disable-legacy=on,disable-modern=off,addr=02.0`.
The original `--net-nic-model virtio-net-pci` and
`tools/net_virtio_claim_markers.json` continue to test the transitional path.
All QMP controls here apply to the known disposable QEMU model only.

## Shared-owner block regression

The exact same final kernel ELF was assembled into a private terminal ISO
SHA-256 `bd1c4f4dbf4f3550022da23edab698a5a134d831dd54bb1d361bda5dc02001f0`.
The existing `tools/test_virtio_modern_blk.py` passed all five native lanes
again: modern BIOS RW, modern UEFI RW, modern UEFI RO, legacy BIOS RW, and
modern BIOS external BME loss. The actual runtime device trace was exactly
sector 0 read, sector 77 write/read for writable controls; RO issued exactly
two reads and zero writes; BME loss issued only the initial sector 0 read and
zero target writes/retries. Every traced completion status was zero. All
independent whole-image byte comparisons passed, with identical expected
prior SHA-256 values. Thus extracting the shared transport and adding the
network owner did not substitute a different block durability or failure path.
This does not independently qualify native filesystem FLUSH/installed boot.
