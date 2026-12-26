# AHCI and NVMe inherited PCI ownership — 2026-12-26

The previous x86 AHCI path enabled PCI bus mastering before even checking the
ABAR, assumed a fixed 8 KiB register mapping, and then performed BIOS handoff
and HBA reset. The NVMe path performed a PCI BAR size probe before stopping the
inherited controller. Both are incorrect ownership order: an active firmware
controller must not be subjected to destructive BAR sizing, and firmware queue
addresses must not be re-exposed to DMA by the new owner.

## Implementation

`drivers/pci.rs` adds a strict read-only assigned memory BAR decoder for known
endpoint register BARs, rejecting high halves, absent, reserved/prefetchable and
unassigned registers. AHCI and NVMe use only the specification-mandated first
0x100-byte fixed controller register header of the firmware-assigned aligned
address before the aperture is sized. This is not a general pre-probe mapping
API: device-class minimum header and trusted firmware assignment are required.
No unknown port/doorbell range is accessed. After controller quiescence, the
new locked `probe_quiesced_memory_bar` refuses a live bus-master bit, verifies
I/O and memory decode/master disabled before any mask write, validates exact
32/64-bit BAR restoration and readback, aperture shape, alignment and extent,
and never restores decode for an untrusted resource. PCI status W1C bits are not
acknowledged by command changes. Existing unrelated legacy PCI callers remain
unchanged; this does not assert that every other caller safely sizes a BAR.

AHCI:

- Preserve inherited bus mastering/interrupt state during required BOHC BIOS
  handoff; reject timeout without reset or BAR sizing. Preserve the W1C ownership
  change notification while setting OOS. Only after handoff set polled command
  state, perform HBA reset, observe reset completion and disable BME with
  readback before the size probe. Unconfirmed reset or PCI command fails closed.
- Validate actual ABAR aperture against CAP.NP and PI and map only the necessary
  register extent. Before enabling BME, stop every implemented port (including
  unattached ports), verify CI/SACT idle, mask interrupts and clear/read back
  inherited command list and received-FIS pointers. The first master enable
  follows publication/readback of driver-owned DMA pointers. Before the new
  owner is established, failed handoff leaves original firmware command state;
  after ownership, failed claims never re-enable inherited master or decode.
- Preserve the exact PRDBC completion, FLUSH CACHE EXT, offline and DMA
  quarantine/retirement behavior of [AHCI completion](ahci-completion-2026-12-26.md).

NVMe:

- Validate fixed CAP/header and polled interrupt mode. Stop inherited CC.EN,
  observe CSTS.RDY=0 and read back CC.EN=0, disable PCI BME with readback, then
  size BAR0. Verify actual aperture covers the queue 0/1 doorbells at CAP.DSTRD;
  reject changed geometry before using it. Clear/read back inherited AQA/ASQ/ACQ.
- Mark new private DMA backing published before the first queue pointer write;
  validate address/queue-depth readback before re-enabling mastering. At drop,
  retire the pages only after confirmed CC/CSTS stop, BME off and admin queue
  pointers clear; otherwise quarantine. All normal writes still use FUA; no
  cache/durability contract or public ABI was changed.

## Host evidence

`rustc --edition 2021 --test tools/test_storage_host.rs -o /tmp/dunit-storage-test`
and `/tmp/dunit-storage-test --test-threads=1`: **50/50 passed**, including
previous AHCI/VirtIO, cache and DMA failure coverage. The new host model invokes
real `claim_controller`; it asserts BAR mask writes cannot occur before BIOS
release, HBA reset completion and PCI command decode/master-off. It also checks
handoff timeout causes no reset or BAR writes, reset timeout causes no BAR writes
and master/decode stay disabled, original command is restored on failed
handoff, successful/failure mappings are balanced, and BOHC W1C notification
is preserved. Additional tests exercise out-of-range PI, 32/64-bit assigned
BAR identity and size, active BME refusal, stuck decode refusal, malformed
aperture, misalignment and failed BAR restore with decode left off. These
failure cases are host models of production code, not claims of physical faults.

## Native QEMU evidence — one exact non-release dual-bootstrap ISO

SHA-256 `a0bcff6ba65ffac96784a96e4d7d358066ebd54cf0edc1c788b8b108f667433b`.
Built and ELF-checked the x86 kernel, ran x86 Q35 TCG / 512 MiB. ARM not retested
for this x86-only delta. Native actual QEMU virtual PCI devices had inherited
**BME on**, and the checked aperture witnesses reported AHCI ABAR **4096 bytes**
(earlier fixed mapping was 8192) and NVMe BAR **16384 bytes**. AHCI reported
`BIOS handoff not required` on QEMU; the full BOHC success/timeout behavior
above was qualified in the host model, not under real firmware ownership.

1. OVMF AHCI normal: read seed, write/flush+readback, last sector, out-of-range
   rejection. Compared all 1,048,576 bytes; only LBA5 changed. SHA before
   `fa158ec97473d9b3eb64978405086a56cca874f986250266afc3e7b2e2da9e91`, after and
   expected `b35e7a17193dfcf2ace9806b0b233653a32a07370efa8248ea3b54a28d45d2cc`.
2. SeaBIOS AHCI pre-write QEMU blkdebug EIO LBA5: real ATA error, stopped port,
   retired DMA, permanently offline with all further reads/writes rejected.
   Entire 1,048,576-byte media unchanged (`fa158ec9…` above).
3. OVMF NVMe 512-byte LBA (4 vCPU): read seed, FUA write+readback, final sector,
   out-of-range rejection; all 1,048,576 bytes compared. Only LBA5 changed:
   `6492908fbf2933fc7be60c5b67f09e46b1e89c2e6d4046c625458ae3948f26a9` →
   `636cf1f8feb93d8a642fb543003e0ae28fd2613cea863c39bcda56bd82dbf9af`.
4. OVMF NVMe 4096-byte LBA (4 vCPU): same operations, all 8,388,608 bytes
   compared, only LBA5 changed: `feb6e4be679cd57fff990de68e58f18ce3637a13da5365d7e0a2457f9ef4b5fe`
   → `9920379dc8966d186dbc13ea8172dbeb7d53ee577a59a5b39e60f014ada37c36`.
5. Actual OVMF QEMU NVMe 1024-byte LBA (unsupported geometry): admin command
   discovery found no supported namespace, `[NVME] controller stopped; DMA retired`,
   no block registration; `blkread: device not found`. All 2,097,152 media bytes
   unchanged, SHA `e086bc88accef0b35a69890243f1419f4f63e6b056fba6f0648ac06741724211`.
6. Existing NVMe DunitFS persistence on regular sparse 160 MiB fixture:
   OVMF write/read `nvme-ok` at `/persist/nvme.txt`, successful close and fresh
   OVMF boot; with HPET disabled the PIT fallback mount read the same content.
   Both runs satisfy the actual ownership marker and DunitFS mount contract.

All seven harness runs passed, no panic, user fault, or unconfirmed PCI command
cleanup. Reproduction (current CI uses Minimal release ISO and includes default
NVMe persistence; `--claim-only` is a local option to isolate the five owner/I/O
lanes):

```sh
python3 tools/test_ahci_completion.py --iso build/dunit_minimal.iso
python3 tools/test_nvme.py --reuse-image
```

This qualification is only against QEMU and host fault models; an actual
physical BIOS handoff, PCI bridge allocation/overlap validation, hotplug,
IOMMU isolation, NVMe hardware stuck-stop injection, full OP8 timing and
power-loss durability remain separate. Existing FUA/flush semantics are retained,
not a claim of multi-block write atomicity. No GitHub workflow run or ARM DMA
claim is made.
