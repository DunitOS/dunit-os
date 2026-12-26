# AHCI exact completion and retirement — 2026-12-26

An ordinary successful PxCI transition is not sufficient to establish the
amount of data that reached the driver. The existing single-port, slot-zero,
non-NCQ AHCI path used the same bounce pages repeatedly, prepared DMA before
checking whether a slot remained active, and treated the clearance of bit zero
as success regardless of the controller-maintained PRDBC. On the success path
for a write this could acknowledge a partially transferred request after a flush;
a short read could expose stale bytes from a previous bounce buffer use.

The native driver now requires an idle PxCI/PxSACT and ready ATA task-file
before modifying memory, rejects other slot activity and host-bus/interface,
overflow and ATA task-file errors, and requires exact PRDBC after completion
(including zero bytes for FLUSH CACHE EXT). The existing ATA write durability
contract is unchanged: the complete write is acknowledged only after the final
successful flush. Setup no longer pretends that writing zero to set-bit
PxCI/PxSACT registers clears stale activity. Retirement still first stops ST/CR
then FRE/FR, now with explicit engine state and CLB/CLBU/FB/FBU readback before
returning any backing pages; an unconfirmed stop or pointer clear quarantines
all backing, never reuses it. The disk stays offline even if a command completes
later. This is not a transactional multi-sector write: earlier complete chunks
may already have reached the device before a later failed chunk.

## Host evidence

`rustc --edition 2021 --test tools/test_storage_host.rs -o /tmp/dunit-storage-test`
and `/tmp/dunit-storage-test --test-threads=1`: **45 passed, 0 failed** with the
real storage driver included. Existing delayed completion, late completion,
active task-file error, DMA ownership, PCI, VirtIO and read-ahead tests remain.
The host HBA fixture derives PRDBC independently from the PRDT descriptors the
driver supplies. Added tests cover zero/short/overlong completion, failed data
write versus invalid FLUSH completion, host-bus errors, unexpected active slots
and NCQ (no changes to descriptor or bounce bytes), and stopped engine with
uncleared DMA pointer (all pages reserved until the observed clear, then freed
exactly once). These are synthetic malformed/late-completion witnesses, not a
claim that the QEMU emulator or physical SATA drive emitted a fabricated PRDBC.

## Native QEMU evidence

One non-release dual-bootstrap ISO (SHA-256
`adfbdc4702535edd407820db5c712dfe01ca135032b113112e1035fd48a89197`),
real x86 guest driver under TCG, Q35 ICH9 AHCI PCI `8086:2922`, 512 MiB RAM.
The x86 kernel was built and ELF-checked in an isolated source stage. ARM was
not retested for this x86-only delta. Reproduction:

```sh
python3 tools/test_ahci_completion.py --iso build/dunit_minimal.iso
```

The disposable test file is constructed inside a temporary directory, is never
a physical device, and is destroyed after full byte comparison. The CI runner
uses the Minimal release image and the existing QEMU automation harness.

- OVMF/UEFI: identified 2,048 sectors, read seeded LBA3, wrote and read back
  LBA5, read last sector and rejected out-of-range write. The driver's successful
  write requires a real FLUSH CACHE EXT completion. Host compared each of
  1,048,576 bytes; only intended LBA5 changed. Original digest
  `fa158ec97473d9b3eb64978405086a56cca874f986250266afc3e7b2e2da9e91`, actual and
  expected final digest `b35e7a17193dfcf2ace9806b0b233653a32a07370efa8248ea3b54a28d45d2cc`.
- SeaBIOS: QEMU `blkdebug` one-shot pre-write EIO at LBA5 reported real ATA
  task-file error. Command-local serial showed `[AHCI] disk offline after ATA task-file error`
  and `[AHCI] port stopped; DMA retired`, followed by `blkwrite: I/O error`.
  A subsequent read, write to LBA6 and another read each returned I/O error.
  Host compared complete media; **no byte changed**, both digests matched
  `fa158ec97473d9b3eb64978405086a56cca874f986250266afc3e7b2e2da9e91`.
  Both harness runs satisfied required/forbidden markers with no panic or user
  fault. This was an actual emulated block-layer pre-write fault, not a simulated
  timeout or a physical-device recovery certification.

Remaining: real physical BM3 hardware, controller-level PCI aperture and BIOS
ownership audit, hotplug/recovery, and OP8 reference timing need separate
qualification; neither this test nor the new error checks promise power-loss
atomicity or change cache policy. The existing QEMU installer/fsck and native
NVMe FUA evidence are separate. No GitHub workflow run is claimed here.
