# AArch64 ECAM discovery (read-only bootstrap)

The ARM single-CPU EL1 bootstrap accepts exactly one enabled direct-root
`pci-host-ecam-generic` FDT host (domain 0). The bounded parser checks the
FDT header, structure tokens, reservation terminator, property lengths,
root address/size cells, the aligned bus-range/ECAM aperture and the
non-overlapping PCI I/O and memory outbound windows. It rejects nested or
ambiguous hosts and unimplemented range flags. Outbound windows are only
described, never mapped. Windows must not overlap non-device memory or
other platform peripherals; an existing PCI framebuffer may reside in
an outbound window. The configuration aperture itself may not overlap the
framebuffer, DTB, UART, GIC, RAM or other non-reserved Limine entries.

Only one function page is mapped at a time into the validated single-CPU
MMU as Device-nGnRnE, privileged read-only, non-executable. Actual AT probes
must prove EL1 reads translate to the expected physical page, EL1 writes
and EL0 reads do not translate. Discovery reads only the vendor/device,
class/revision and header dwords, respecting the FDT's bus range and the
multifunction header flag. The mapping is removed with TLB invalidation;
only owned page-table frames may be recycled, never the device physical
address. PMM accounting must be unchanged after enumeration.

The QEMU virt integration identifies the host bridge and both VirtIO
endpoints, including the display controller (vendor 1af4, device 1050,
class 0380) and the storage controller (vendor 1af4, device 1004,
class 0100). The later read-only [VirtIO metadata discovery](virtio-pci-discovery.md) reads BAR indicators for the detected VirtIO endpoints without sizing them. Neither path enables PCI command bits, programs bridges/interrupts, loads drivers, or performs DMA. It does
not constitute physical platform qualification or a usable ARM GPU or
storage driver.

The pure parser/scan tests can be run on an ordinary host:

```sh
rustc --edition 2021 --test tools/test_arm64_pci_host.rs -o /tmp/dunit-pci-host
/tmp/dunit-pci-host
# Optional genuine QEMU-generated FDT fixture:
DUNIT_PCI_DTB=/path/to/virt.dtb /tmp/dunit-pci-host --ignored --nocapture
```

Native validation uses the existing architecture smoke target and the same
QEMU harness, preserving the IRQ, user-root and memory markers.
