# Transitional VirtIO-net checked queue ownership — 2026-12-26

The existing VirtIO-net driver reported any used-ring TX length as completed
although the TX descriptor chain is entirely device-readable. It also retired
published DMA on status=0 and PCI BME-off alone, without checking that the RX/TX
PFN registers were reset. Its PCI discovery disabled inherited mastering and
sized the legacy I/O BAR before resetting the controller. These are concrete
completion, acquisition and reclamation defects, not a new network protocol.

## Implementation

- A strict assigned I/O BAR decoder and checked quiesced I/O probe extend
  the [storage PCI claim](storage-pci-claim-2026-12-26.md) helpers. An active
  bus-master bit or unconfirmed decode-disable forbids all mask writes. Exact
  address restore, power-of-two extent, alignment and command readback are
  checked before restoring I/O decoding. A failed probe is quarantined, not
  endlessly retried at a potentially relocated address.
- The recognized transitional VirtIO-net function may access only the fixed
  legacy common register header at its firmware-assigned, at least 32-byte
  aligned I/O BAR before sizing. Reset inherited status, verify PCI BME-off,
  both relevant queue PFNs zero, and status still zero; then size the BAR.
  Validate the full config extent and recheck state after the probe. No
  unassigned or misaligned header access. Firmware MSI/MSI-X modes remain
  unsupported by this polled legacy layout. No arbitrary offload, MQ or
  control queue feature is negotiated; only the two actual RX/TX queue
  addresses are used and checked by this driver.
- Check status ACK/DRIVER, guest feature readback, queue-selector identity and
  both published queue addresses. Private DMA is published before installing
  PFNs, and bus mastering starts only after verified installation. Early
  negotiation/OOM errors reset the device again; unconfirmed cleanup prevents
  another queue owner from being admitted.
- The used-ring completion check validates descriptor identity and the
  maximum device-written length before relinquishing slot ownership. TX must
  report exactly zero; RX must not exceed its header+payload buffer. Invalid
  completions fail the session without acknowledging/recycling that slot.
- On stop, verify reset, PCI BME-off, both PFNs cleared, and stable reset
  status before retiring DMA. Otherwise quarantine both published backing
  regions and disable decode/interrupts; the separate CPU receive queue can
  still retire. A revoked owner remains revoked. No change to public packet
  ABI, capability/boot catalog, network service policy or feature set.

## Host evidence

`python3 tools/test_net.py`: **43/43 passed**, comprising 11 reference Intel,
3 Intel discovery, 5 RTL8139, 7 RTL8168 register, 6 RTL8168 ring, and 11
VirtIO-net tests. The production driver tests model inherited live status/queue
PFNs; the fixture asserts sizing occurs only after reset, PCI master-off and
PFNs clear. The new negatives cover stuck inherited reset, reset status zero
with stale PFNs (before allocation and after queues are published), unaligned
I/O base before header access, BAR probe failure, wrong selector readback,
feature readback failure, and nonzero TX used length (1, 60, u32::MAX). They
verify no improper completion count or retry, no probe/allocation on failed
initial acquisition, and no free of published DMA on unconfirmed reset.

`rustc --edition 2021 --test tools/test_storage_host.rs -o /tmp/dunit-storage-test`
and `/tmp/dunit-storage-test --test-threads=1`: **51/51 passed**. The production
PCI I/O probe rejects active BME, stuck decode, wrong assigned address and
malformed mask; it preserves PCI status and the restored BAR. Prior AHCI/NVMe
and PCI memory-probe host tests remain unchanged and passing. These malformed
register/used-ring samples are host fixtures, not fabricated hardware faults.

## Native private test, 2026-12-26

One exact non-release x86 ISO SHA-256
`fd9139eade5ba286116fb7caff18e8c60cceb09d9dfb6e08b1cb4f5f8c359944`.
The real native x86 kernel was built and ELF-checked, genuine unmodified
`init` and `netd_fixture` were compiled/ELF-checked from the same source stage.
The private boot archive contains only `/app/init`, `/system/libexec/netd_fixture`
and the pre-existing `tests/fixtures/net-live` boot-service manifest. It runs
the actual supervisor and packet capability grant, without the compositor or
new rights/syscalls. The original full GUI `net_live_markers.json` gate is
not changed; this separate network-only fixture makes no desktop claim.

Native Q35 QEMU TCG, 512 MiB/4 vCPU, actual `1af4:1000` transitional PCI
VirtIO-net (`disable-modern=on,disable-legacy=off`), bounded localhost TCP QEMU
wire peer. In both OVMF and SeaBIOS runs:

- Verified legacy I/O acquisition, actual polled `virtio-net` queue and
  noninheritable child authority. Matched ARP, ICMPv4, UDP DNS, TCP DNS,
  retransmitted SYN, split reply, cached NXDOMAIN, alternate DNS server,
  and two interleaved listener streams per session.
- First real service exited code 7 with live queue; observed reset/PFN-clear/
  BME-off DMA retirement, supervised restart, actual fresh packet session.
  Second service completed and revoked its queue (`EPIPE`/`HANGUP`), with
  another observed retirement. The fixture explicitly waits for two retirements.
- Independent peer receipt: **40 guest packets**, 2,674 guest bytes, **46 host
  responses**, 2 TCP rounds, 4 passive streams, 14 passive packets, distinct
  guest identifiers `[3, 5]`, 0 peer errors. Required/forbidden markers checked;
  no panic, user fault, quarantine or PCI cleanup failure.

### Reproduction

Use the regular x86 production kernel build (not a smoke-only kernel), and
compile only the existing supervisor/fixture, e.g. from the repository root:

```sh
export CARGO_TARGET_DIR="$PWD/build/net-fixture-target"
for app in init netd_fixture; do
  (cd userspace/system_apps/$app && cargo build --release \
    --target ../../../userspace/x86_64-unknown-none.json \
    -Z build-std=core,alloc -Z build-std-features=compiler-builtins-mem -Z json-target-spec)
done
python3 tools/prepare_net_virtio_claim_fixture.py --kernel build/kernel.elf \
  --init "$CARGO_TARGET_DIR/x86_64-unknown-none/release/init" \
  --fixture "$CARGO_TARGET_DIR/x86_64-unknown-none/release/netd_fixture" \
  --limine limine --output build/net-virtio-claim.iso
python3 tools/qemu_test.py --iso build/net-virtio-claim.iso \
  --markers-file tools/net_virtio_claim_markers.json --net-nic-model virtio-net-pci \
  --uefi --accel tcg --cpus 4 --qmp-transport stdio --workdir build/net-claim-uefi \
  --boot-timeout 180 --timeout 240 --post-boot-delay 0 --linger 1 --json
```

Repeat without `--uefi` in a distinct `--workdir` for SeaBIOS. The builder
verifies ISO kernel, initrd, and actual El Torito x86 EFI loader readback. The
existing CI host suites automatically include both sets of added tests; this
private native runner is reproducible and is not a new release ISO or a claimed
GitHub CI result. Native hardware-fault injection, MSI-X, modern VirtIO-net,
IOMMU, physical NICs, sustained 10-minute flood, other drivers' inherited BAR
claim order and desktop qualification remain separate. No physical NIC or ARM
DMA claim.
