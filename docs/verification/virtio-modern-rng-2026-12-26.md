# Modern-only VirtIO PCI entropy — 2026-12-26

Scope: private x86-64 QEMU q35, SeaBIOS/OVMF, TCG, 512 MiB, four vCPUs. This
is not a statistical entropy-quality certification, installed-system test,
ARM DMA/device support or physical-hardware qualification. The private root
archive contains exactly one real marker file; it is not a release/desktop
image. Native Green Tea entropy initialization and built-in terminal are
exercised without any substituted userspace implementation.

## Baseline and change

Before this correction the legacy-only RNG driver selected `1af4:1005` and
ignored modern-only `1af4:1044`. The actual previous kernel with an exclusively
modern QEMU RNG attached reached terminal readiness; external QMP checked PCI
00:05.0 ID `10441af4`, while no Green Tea RNG availability was advertised and no actual RNG pushes
were traced. Replayed baseline ELF SHA-256
`1af75b4e1f2c9a695ba1525e42bc5da23809e7308093a14a43403372d31e03db`,
ISO SHA-256
`bdb109b25eec060ee98124095982506c5d306181c21218dcea6242d69f375632`.
The post-change device uses the same standard bounded PCI_CFG shared owner
already native-qualified for modern block and network. VirtIO entropy has no
specified device configuration structure (see [VirtIO 1.2 §5.4](https://docs.oasis-open.org/virtio/virtio/v1.2/virtio-v1.2.html));
the owner accepts a missing device-specific capability only for an exact
claim requiring zero configuration bytes. Block/network cannot bypass their
nonzero config region requirements. The host entropy model deliberately
provides no device-config capability, independently checking this contract.

Exactly VERSION_1 is negotiated, with no optional feature bits, no interrupt
or new ABI/rights. Legacy preference remains intact when both variants are
present. The polled split queue has the previous checked bounded allocation
budget; private queue and writable data pages are published before first
physical address publication, and checked queue binding, pointers, enable,
BME and DRIVER_OK precede request. Initial entropy availability requires
64 actual bytes from valid device completions. No zero/malformed completion
or fabricated bytes count as device entropy. A positive short completion is
copied exactly, followed by buffer erasure; on timeout the already valid
prefix could be mixed in this historical transport qualification but could not
advertise an incomplete source as ready. The subsequent strict [entropy
readiness policy](../architecture/entropy-readiness.md) discards incomplete
seed deliveries and requires the complete request before crypto admission.
An initialization attempt cannot reclaim an unconfirmed former queue a second
time. On invalid completion, ownership loss or timeout, DMA stays retained
until status zero, master-off, queue disabled, cleared physical pointer words,
ISR acknowledgement and sanitized PCI command restoration are confirmed;
otherwise no DMA backing is recycled. The private data page is zeroized
before confirmed retirement, not touched after unconfirmed reset.

## Native results

QEMU 10.0.13 (Debian 1:10.0.13+ds-0+deb13u1) and restored pinned Limine.
The exact production x86 ELF built warning-free, SHA-256
`2a320f5490d0389351c2beeaad5d259f33a367b46cc346a49b3bf3af0945af39`;
private ISO SHA-256
`90345b1b84172f9aa4837524bebf8f5699dedde79074efa79cea9484b2a76b8a`;
private one-file DUNITRD1 archive SHA-256
`b748467f360b08a84245c9252f3c560e95cfe7c3df62a8391a19b3a6aeac3d29`.
Every lane reached actual terminal readiness. QEMU trace records only the
requested/pushed byte counts, never random byte contents. The device uses
actual QEMU `rng-random` backed by the host entropy device.

| Native lane | Actual device push and guest result |
|---|---|
| Modern-only BIOS | Exactly one positive 64-byte push; 1024-entry ring (28678 bytes); `seeded=64B` |
| Modern-only UEFI | OVMF's prior sixteen 4-byte pushes followed by a 64-byte kernel push; `seeded=64B` |
| Modern-only BIOS, max-bytes=1 / period=600000 | Exactly one 1-byte push; bounded timeout, `DMA retired`; `unavailable initial_bytes=1B`, no readiness |
| Legacy-only UEFI | Actual final 64-byte push, previous valid readiness contract unchanged |
| Legacy-only BIOS, max-bytes=1 / period=600000 | Exactly one 1-byte push; previous bounded timeout/retirement, no readiness |

Only kernel initial 64-byte (or actual incomplete 1-byte) delivery is claimed;
pre-kernel firmware requests do not count as Green Tea entropy. This is why
the intentionally one-byte-per-long-period lane uses BIOS, not OVMF.

Independent external QMP verifies known virtual RNG PCI capability
metadata on exact RNG PCI function 00:05.0, checked selected BAR/offset/width
readback, and actual common registers (no entropy contents or arbitrary BAR
mapping). Both positive modern lanes checked status=15, queue_enable=1 and
size=1024, plus six actual physical queue-address words. BIOS live command
0507, descriptor/driver/device physical addresses 67000/6b000/6c000; UEFI
0407 and 14000/18000/19000. Both independently satisfy nonzero aligned base,
+16384 available-ring and +20480 used-ring offset. There were 38 exact
external register reply checks in each live lane. The actual throttled
modern BIOS lane had final PCI command 0103 (BME off), status=0,
queue_enable=0 and all six pointer words zero (35 exact external reply checks).
This confirms device retirement independently of the guest log; neither
legacy lane ran modern indirect-window inspection.

## Host verification / reproducing

The 13 production RNG host tests passed warning-free, including legacy
coverage, modern no-device-config and mandatory-config refusal, exact
multi-request positive bytes and erasure, partial prefix then timeout,
invalid length/head/index and ownership loss, no synthetic initial success,
partial queue-pointer publication with unconfirmed reset quarantine, IRQ/
FEATURES_OK/notification/size refusal and one-shot startup. The existing
58 storage/PCI, 62 network and 9 strict capability host tests also passed
against this shared owner. No native ARM transport is implied.

Build the repository production x86 kernel with its prescribed flags and a
valid private terminal ISO. `tools/prepare_modern_rng_markers.py --mode
bios|uefi|throttle-bios --output <new marker JSON>` generates the exact QEMU
model checks. Pass the file to `tools/qemu_test.py` and attach
`--qemu-arg=-object --qemu-arg=rng-random,id=modernrng,filename=/dev/urandom
--qemu-arg=-device --qemu-arg=virtio-rng-pci,rng=modernrng,disable-legacy=on,disable-modern=off,addr=05.0`;
add `--uefi` for OVMF, or append `,max-bytes=1,period=600000` to the device
specification for the SeaBIOS negative lane. The trace event file lists
`virtio_rng_request`, `virtio_rng_popped`, `virtio_rng_pushed`, and
`virtio_rng_guest_not_ready`; pass with QEMU `-trace events=<file>` through
the harness. Legacy runs use the original `virtio_rng_markers.json` and
`virtio_rng_throttle_markers.json`, with `disable-legacy=off,disable-modern=on`.
The QMP scripts act only on identified disposable virtual hardware.
