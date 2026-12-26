# xHCI ownership and DMA retirement (2026-12-26)

A private x86 native-kernel QEMU TCG test, not a physical USB certification.
The previous driver mapped a fixed 64 KiB after probing plausible BARs,
enabled bus mastering before validating the device, ignored the legacy
ownership wait result, and did not release a tracked set of DMA pages on an
idle/error path. The correction uses the existing quiesced x86 PCI resource
owner, validates only assigned xHCI BAR0 memory resources and checks actual
capability, operational/ports, doorbell and interrupter register extents.

The legacy capability chain is walked in checked bounds before any
ownership write. The OS semaphore is requested by byte access; a verified
release is required before touching SMI control, which preserves reserved
fields and clears only actual W1C status. A timeout does not report success
or proceed to operational writes. See Intel xHCI specification sections
4.22.1 and 7.1:
https://www.intel.com/content/dam/www/public/us/en/documents/technical-specifications/extensible-host-controler-interface-usb-xhci.pdf

Every command/event ring, device/input/output context, scratchpad and HID
buffer is tracked by an ownership arena using private 4 KiB DMA32 regions.
Unpublished allocation failure releases local allocations. Once published,
pages are retained until positively verified halt/reset (including empty
DCBAAP, CRCR, ERST size/base) and PCI bus-master disabled readback. On
uncertainty published memory and MMIO mapping are quarantined. No physical
device- or ARM-specific DMA coherency claim follows.

The enable order is deliberate: old DMA addresses must be reset and empty,
then the new arena must be initialized and marked published, then PCI
master may be enabled before register programming. The QEMU xHCI model can
fetch the Event Ring Segment Table when its address is programmed; the
intermediate build that enabled DMA only afterwards timed out on the first
command. The final ordering passed real HID command completion and input.
Upstream implementation reference:
https://github.com/qemu/qemu/blob/master/hw/usb/hcd-xhci.c

## Exact final test image and evidence

Private dual-bootstrap ISO SHA-256:
`dc69b24cf82269fea428eb46d0a40467d0a214697a417b7ada83dd1d424e009e`.

- UEFI, QEMU q35, one idle qemu-xhci controller: actual BAR0 16384 bytes,
  no legacy ownership capability on that virtual controller, checked
  halt/reset/empty DMA addresses/disabled PCI master, four ring pages
  retired, normal terminal readiness. No missing or forbidden markers.
- SeaBIOS, QEMU q35 with i8042 disabled, direct qemu-xhci USB keyboard:
  actual BAR0 16384 bytes, command slot enabled, HID keyboard bound port 5,
  slot 1, DCI 3, 8-byte reports, calculator outputs 222, 143, 371 with
  Shift/Backspace/history and both calculator exits 0, VFS handles clean.
  No initialization/command failures or forbidden markers.
- 25 host tests passed with warnings denied, including malformed
  extended-capability bounds/aliases, legacy ownership release/stuck BIOS
  with no SMI writes, SMI readback refusal, exact command-completion pointer,
  unpublished allocation rollback, post-publication arena tracking,
  verified retirement and uncertain ownership quarantine.

The virtual controller exposes no legacy BIOS semaphore; that timeout and
release protocol were exercised using deterministic host register callbacks,
not a real BIOS-owned controller. Physical firmware handoff, external hub
and hotplug support, noncoherent/ARM DMA, controller runtime fault recovery
and broader USB classes remain outside this qualification.
