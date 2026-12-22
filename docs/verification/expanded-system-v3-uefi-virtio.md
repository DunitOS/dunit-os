# Expanded System v3: UEFI/VirtIO software qualification

Two sequential QEMU TCG boots passed on one newly generated regular
384 MiB image of the opt-in Installed Minimal preview. The image had a
160 MiB read-only DunitFS System v3 and Data v2. The test only adds an
explicit `uefi-virtio` choice to the expanded fixture; BIOS/AHCI remains
the default and the independent [UEFI/AHCI witness](expanded-system-v3-uefi-ahci.md)
is unchanged.

The actual host candidate was tree
`c073c3f0d64647684c6d7c221b680c9bd9ba8136` on
`83fbfd2aabc21cb39d165ca298a32b6cb10b583e`, with the two-file test patch
SHA-256 `a12be1244e3e953bb0916b7c6f707765e2d2c6149e6160295986b2243a761045`.
The actual nine native/Limine files were byte-matched historical inputs
from the `eedb7c9198e5531dbda0444e3929d3c237a06b01` donor: kernel,
installed init, Calculator, dsh, dufetch, fsck and three Limine pieces.
The active source/profile files and twelve host tool/firmware inputs were
also SHA-matched. This was not a rebuild of the current stock kernel or
applications.

## Reproduce the lane

Use a prepared ordinary Minimal build with installed init, a matching
OVMF CODE/VARS pair and a new private scratch directory:

```sh
python3 -B tools/test_expanded_system_preview_host.py
DUNIT_OVMF_DIR=/absolute/ovmf/pair python3 -B tools/test_expanded_system_preview.py \
  --lane uefi-virtio --workdir /absolute/scratch/new-expanded-uefi-virtio-report
```

The driver creates its own disposable regular image. Do not pass an
existing disk or real device. The measured lane used Q35/TCG with four
presented vCPUs, QMP stdio, read-only OVMF CODE, and a distinct private
VARS copy for each scene. The disk was attached with the existing
`virtio-blk-pci,drive=dunitboot,disable-modern=on,disable-legacy=off,bootindex=1`
flags. There was no controller fallback or automatic retry.
The test-only observer in the retained raw bundle also pins the donor
bytes, enforces ordered literal raw scopes, and records the resource
guard. A run with rebuilt inputs needs its own result.

## Actual guard and results

- In both serial logs, HAL start, UEFI, the unique `vd0` registration
  (786,432 sectors), GPT partition 2 at LBA 296960, and the expected root
  appeared in that order. The official harness had no missing or
  forbidden markers; the observer bound each command scope to literal
  stdout in the raw log.
- Installed Terminal kept System read-only, ran Calculator with results
  413 and 701, then read immutable asset 069 at LBA 366370 (past the
  previous System end, LBA 362496) and returned to the installed shell.
- Explicit Archive Recovery did not expose installed init, dsh or
  Calculator and returned the exact rescue search path
  `/system/bin:/app`.
- Both GPT copies and their tables, mirrored FAT32 (290,333 data
  clusters), and actual Stage 3, EFI, kernel, same-build rescue and
  selected menu files were checked before the two boots. GPT and System
  stayed byte-identical; each boot preserved its ESP after the
  deliberate menu selection. Only Terminal provisioning changed Data;
  Recovery preserved the provisioned Data byte-for-byte.

The separate mock-only gate passed 21 cases before the actual run.
The actual outer guard recorded 192 resource samples and no surviving
child after 47.501 seconds. Minimum available RAM, temporary and
workspace bytes were 5,571,563,520, 3,236,163,584 and 9,045,536,768,
respectively, above the 5, 2 and 8 GiB continuous floors. These are
launch safeguards, not performance measurements.

| Evidence | SHA-256 |
| --- | --- |
| Terminal full serial | `611eb60f5302a5563971b925dd582005276b99b8ffcd7ce626555469082609ee` |
| Recovery full serial | `2d134f3c98dd6e00879ae6e1762a7f153ad90a90e74829ad28376d9df66374ca` |
| Two-scene partition summary | `ca20b167da67276e99154144a0ce74b58d0d22554fa791fa32f93d259974c740` |
| Resource guard journal | `8b7d5a26c4199121bdf4fc9b698ca7a5fe6290ac70dc717db8b9dc25d9a0faf0` |
| Staged inputs | `e31689f7c72f8e644b313a757f1db3008fece7d54ad1d739a05452068492d8a4` |
| Native raw bundle | `df7989bfde522aab7a64c9a225367f468c5ba9bf90ec4bcee36dbf6ff65f2cea` |

This narrow result does not qualify expanded BIOS/VirtIO, the full M5
matrix, an installed desktop, physical hardware, new defaults,
repartitioning or migration of existing installations.
