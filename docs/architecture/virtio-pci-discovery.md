# Native VirtIO PCI capability discovery

The shared `kernel/src/drivers/virtio_pci_caps.rs` decoder accepts a bounded
read-only conventional PCI DWORD reader. It is independent of CPU ISA and
ECAM/legacy PCI accessor implementation. The AArch64 bootstrap supplies the
existing checked, temporary, EL1-only read-only Device mapping. The x86
modern-only VirtIO block and network owners consume the same decoder and an
optional PCI_CFG capability position via a common polled transport. The
existing x86 GPU transport is unchanged.

The decoder checks the VirtIO vendor/device identifier, type-0 header and
capability-list status, exact pointer alignment/bounds, repeated pointers,
overlapping capability bodies and recognized capability lengths/offset
alignment. It retains multiple same-type candidates in list order and ignores
reserved types/BAR indices. BAR pairs retain their I/O or memory width,
prefetch flag and assigned address; a 64-bit high half is not an independent
BAR. Arithmetic uses checked 64-bit PCI/CPU addresses. An absent/zero BAR or
a range outside its containing firmware window is unsupported, with no
invented address.

Do **not** make a blanket snapshot of PCI config bytes on VirtIO devices:
the indirect PCI_CFG data field can itself trigger a device register access.
Only the list headers, known common/notify/ISR/device capability metadata,
notify multiplier and BAR indicator registers are read. Unsupported
capability bodies, including indirect PCI_CFG selector/data, are not accessed
by discovery. An owning x86 block or network driver can later use the standard
device-local PCI_CFG mechanism described in [the transport boundary](virtio-transport.md).
The read-only ARM64 bootstrap does not execute this mechanism.

A firmware-window candidate proves only an enclosing CPU/PCI window for
the advertised metadata. It cannot prove the true BAR aperture length or
device ownership. This probe does not size or modify any BAR, change PCI
command bits, map a device register, negotiate features, configure interrupts
or queues, or initiate DMA. Device-specific configuration lengths and
queue notification extent require later driver validation.

QEMU virt UEFI exposes modern capabilities for VirtIO GPU (1af4:1050) and
the transitional VirtIO SCSI controller (1af4:1004). The observed BAR4
memory64 candidates are 0x8000000000 and 0x8000004000, respectively, in
the checked outbound PCI memory window. Both advertise common, ISR,
device and notification regions at offsets 0x0, 0x1000, 0x2000 and 0x3000
with length 0x1000 and notify multiplier 4; this qualifies discovery only,
not GPU/storage operation.

Host regression tests:

```sh
rustc --edition 2021 --test -D warnings tools/test_virtio_pci_caps_host.rs -o /tmp/dunit-virtio-pci
/tmp/dunit-virtio-pci
```

The ARM dual-bootstrap smoke requires complete modern capability metadata
for the two VirtIO devices in its QEMU CD-ROM fixture; absence or malformed
lists fail that test. Firmware BAR assignment can vary: unassigned addresses
remain explicit unsupported placements even when the metadata is complete.

Protocol reference: [OASIS VirtIO 1.2, PCI bus transport §4.1.4](https://docs.oasis-open.org/virtio/virtio/v1.2/cs01/virtio-v1.2-cs01.html).
