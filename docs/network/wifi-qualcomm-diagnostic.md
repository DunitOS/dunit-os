# Qualcomm PCI firmware inventory (diagnostic only)

The native boot inventory recognizes the Linux v6.15 `ath10k`, `ath11k` and
`ath12k` PCI identities. This is not a managed wireless driver. The existing
wireless PCI class/type-0 check applies before any candidate is inspected. No
additional hardware register access, PCI claim, BAR sizing, MMIO mapping, IRQ
configuration, bus mastering, DMA allocation, RF operation or new rights
are introduced. The log continues to say `transport=unavailable`.

| PCI candidate | Ancestor | Candidate firmware directories (not selected) |
| --- | --- | --- |
| `168c:003c`, `0777:11ac` | ath10k | QCA988X/hw2.0 |
| `168c:003e`, `168c:0041` | ath10k | QCA6174/hw2.1, hw3.0 |
| `168c:0042` | ath10k | QCA9377/hw1.0; PCI identity alone is ambiguous |
| `168c:0040`, `0046`, `0050`, `0056` | ath10k | QCA99X0/hw2.0, QCA9984/hw1.0, QCA9887/hw1.0, QCA9888/hw2.0 |
| `17cb:1101` | ath11k | QCA6390/hw2.0 |
| `17cb:1103` | ath11k | WCN6855/hw2.0 and upstream hw2.1 aliases; QCA2066/hw2.1; QCA6698AQ/hw2.1 |
| `17cb:1104` | ath11k | QCN9074/hw1.0 |
| `17cb:1107` | ath12k | WCN7850/hw2.0 |
| `17cb:1109` | ath12k | QCN9274/hw2.0 |

The WCN6855 PCI identity includes devices sold in many laptop form factors;
its SoC version/subversion distinguishes the three candidate runtime trees.
The PCI revision or module marketing name is not that hardware version. The
QCN9274 hw1.0 transport exists upstream but the pinned distribution lists a
hw2.0 firmware only. No fallback from an unknown revision is selected. The
WCN6855 hw2.1 files are upstream symlinks to hw2.0 bytes; the diagnostic
uses canonical hw2.0 archive paths instead of duplicating payloads. For ath10k
the listed files are bounded candidate examples rather than the complete
upstream firmware API fallback sequence; legacy board.bin is not board-2.bin.

The diagnostic searches `/system/firmware/qualcomm/<upstream-relative-path>`
only in the boot archive. Missing, duplicate, malformed and opaque files are
separate results. `board-2.bin` is checked for its family magic, complete
aligned outer/inner IEs, name/data pairing and bounded printable alias names.
Multiple names for one data object are permitted and counted, never matched;
extra groups are extended board data (ath10k) or regulatory data (ath11k/12k).
Ath10k API envelopes and QCN9274 ath12k API2 are checked for their distinct
magic, complete aligned records, unique known fields and required image IEs.
The actual QCN9274 container includes AMSS, M3 and dual-MAC images, but none
is selected. Standalone `amss.bin`, `m3.bin`, legacy `board.bin` and
`regdb.bin` remain opaque; only a nonempty file within the 32 MiB diagnostic
limit is reported. `container=bounded` is structural evidence, never
hardware authentication, calibration/regulatory admission or load readiness.
Unrecognized future records fail closed. Maximum 4,096 IEs per container.

The exact 38 official candidate files were checked using the host runner:

```
python3 tools/test_wifi_qualcomm_firmware.py --firmware-dir /path/to/linux-firmware
```

The optional directory must contain the specific linux-firmware 20250613
files (peeled commit `12fe085fa4096dedd82a9af0901fb8721379011f`). Every file's
size and SHA-256 are in `tools/wifi_qualcomm_firmware_pins.json`. Do not
package unofficial substitute blobs, omit `LICENSE.QualcommAtheros_ath10k`
and applicable upstream per-file notices, or infer board selection from a
valid container. Stock release contents are unchanged.

## Next implementation boundaries

1. A driver must own the PCI function exclusively and verify power state,
   safe reset/teardown, a valid assigned BAR0, bounded resource sizing only
   when quiescent, and interrupt ownership before mapping. The upstream
   contract uses BAR0 for all three families: ath10k and ath12k 32-bit DMA;
   ath11k 36-bit streaming and 32-bit coherent DMA. Start with the Dunit
   allocator's verified low-memory bound; do not enable bus mastering while
   prior DMA ownership or transactions remain uncertain. Quarantine uncertain
   pages on teardown instead of reclaiming them.
2. Separate transport generations: ath10k BMI/CE firmware boot and hardware
   chip identity; ath11k MHI startup, QMI memory/board handshake, CE/HTC/WMI
   control and SRNG datapath; ath12k distinct MHI, firmware envelope,
   resource/register and data-path layout. Implement one hardware-specific
   stepping at a time; WCN6855/QCA6390 laptop targets are useful first. Use
   actual SoC identity and QMI chip/board identity before selecting board
   calibration, firmware and regulatory data. Reject unsupported/ambiguous
   identities, missing board matches and failed timeouts; no fabricated READY.
3. Prove native authenticated firmware boot, factory MAC, regulatory profile,
   bounded passive scan, and verified DMA retirement on named physical silicon.
   No RF transmission before hardware-specific channel/power/regulatory
   admission. Then implement the managed station association and Ethernet
   data path beneath the scoped netd contract, with real completions, WPA2,
   DHCP, bidirectional traffic, disconnect/recovery and later WPA3/PMF.
   Never claim QEMU absent-controller tests prove physical connectivity.

Primary references: [ath10k PCI table](https://github.com/torvalds/linux/blob/v6.15/drivers/net/wireless/ath/ath10k/pci.c),
[ath10k hardware format](https://github.com/torvalds/linux/blob/v6.15/drivers/net/wireless/ath/ath10k/hw.h),
[ath11k PCI revisions](https://github.com/torvalds/linux/blob/v6.15/drivers/net/wireless/ath/ath11k/pci.c),
[ath11k board parser](https://github.com/torvalds/linux/blob/v6.15/drivers/net/wireless/ath/ath11k/core.c),
[ath12k PCI revisions](https://github.com/torvalds/linux/blob/v6.15/drivers/net/wireless/ath/ath12k/pci.c),
[ath12k envelope](https://github.com/torvalds/linux/blob/v6.15/drivers/net/wireless/ath/ath12k/fw.c),
[linux-firmware manifest](https://gitlab.com/kernel-firmware/linux-firmware/-/blob/12fe085fa4096dedd82a9af0901fb8721379011f/WHENCE).
