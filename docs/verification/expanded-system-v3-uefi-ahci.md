# Expanded System v3: UEFI/AHCI software qualification

One QEMU TCG run qualified two boots of the opt-in Installed Minimal
preview: a newly created regular 384 MiB image, with 160 MiB read-only
DunitFS System v3 and Data v2. The installer and official guest harness
were the existing checked implementations, with the test-only expanded
lane selector and the Terminal/Recovery scene contract unchanged.

The reviewed host input tree was
`a0dbdf74c1d1ab03699ab1717a86ffa524cc768d`, based on
`1041d06d15f7a70521dd5b30d18c77065b5f3496` plus the test-only lane source.
The native kernel and apps were the byte-matched historical
`eedb7c9198e5531dbda0444e3929d3c237a06b01` donor, not a rebuilt or
qualified current stock image. The nine donor files were the kernel,
installed init, Calculator, dsh, dufetch, fsck and three Limine pieces.
The previous BIOS/AHCI result and the earlier FAT32 failure remain
separate evidence; neither was replayed as UEFI.

## Reproduce the lane

Use a prepared ordinary Minimal build with installed init, a matching
OVMF CODE/VARS pair and a new private scratch directory. Keep the donor
identities if reproducing this exact result; a rebuilt set is a new test.

```sh
python3 -B tools/test_expanded_system_preview_host.py
DUNIT_OVMF_DIR=/absolute/ovmf/pair python3 -B tools/test_expanded_system_preview.py \
  --lane uefi-ahci --workdir /absolute/scratch/new-expanded-uefi-report
```

The driver creates and owns its disposable image. Do not pass an existing
disk or device. Without `--lane`, it still selects BIOS/AHCI. Use an
exclusive run with at least 8 GiB workspace free, 2 GiB temporary storage
free and 5 GiB RAM available before the image and each scene. The recorded
run sampled those same floors continuously and did not relax them.

The guest was Q35/AHCI with four presented vCPUs and QMP stdio. The existing
runner opened OVMF CODE read-only and copied the pristine VARS template into
a different private file for each boot. CODE SHA-256 was
`624e06de18b4fa535e90db7160d00d3d07d206422b89999bf1e27d920264e4e0`;
the VARS template SHA-256 was
`5d2ac383371b408398accee7ec27c8c09ea5b74a0de0ceea6513388b15be5d1e`.

## Actual observations

1. **Installed Terminal:** raw serial identified UEFI and AHCI disk `sda`,
   GPT partition 2 at LBA 296960, then the installed read-only root.
   Calculator returned exact 413 and 701 and exited; the shell read the
   exact immutable asset 069 at LBA 366370 (beyond the former System end),
   then a separate echo confirmed control returned to the installed shell.
2. **Explicit Archive Recovery:** after selecting the original ESP menu
   entry without replacing its command line, the second boot reported
   `reason=explicit-recovery`. Attempts to launch the installed init, dsh
   and Calculator each returned not found. The rescue search path read
   exactly `/system/bin:/app`. This was not an automatic fallback test.

Both official guests returned zero and passed their marker budgets. The
raw check required each nonempty command output to occur exactly once in
ordered, nonoverlapping serial scopes for that boot and verified the literal
stdout there, not just the runner JSON or successful exit. The known
Calculator terminal-mirror copies remained inside the same command scope;
extra, reordered or out-of-scope witnesses were rejected by mock controls.

Both boots used actual ESP readbacks of Stage 3, EFI, kernel, same-build
rescue and the expected menu; each FAT32 readback had 290,333 data clusters.
The actual post-Terminal partition headers still identified System as
`DUNITFS3` and Data as `DUNITFS2`. The two GPT copies and System stayed
unchanged. Terminal provisioning was the only Data change, and Recovery
preserved the provisioned Data. Neither VM changed its initial ESP; only
the intentional menu selection distinguished the two initial ESP hashes.

| Witness | SHA-256 |
| --- | --- |
| Terminal raw serial | `fc545791211727cb8bca17aea0e27cdde0372f3e8b48dfe45520382f85346e1d` |
| Recovery raw serial | `00a2e6e01813f81b911832ecb86aa3697c4bf51a4c85ea1088c903d03d920b66` |
| Two-scene partition summary | `dd5af5c52db4f18e7e8dc04c7f67ae187c4d2bc27716b54072e311e99f79bdbb` |
| Resource guard log | `cb03ff2ce0d250ce112e6d6ae2572ca1a12afc73c7df5231dfb44b79e4ac62a0` |
| Both GPT headers and arrays | `79141821d6134d1fc891fc2fc97d6ceafed55674d86be454251938a38b73b451` |
| Terminal ESP | `2977c7a0ed634db2b731d10f0fdc2d4a105940c44825e1eef9f72e9594819f25` |
| Recovery ESP after selection | `4e83b3827db4bfa05e915392e1babb7fa8596e8af1ab9d7af89c84042dd2f927` |
| Unchanged System | `158f61c06fc27f3be79e0ec7fe50fb340d9a814be8c5bd1879da7b99065b83d8` |
| Blank Data before Terminal | `853d6df68cb23e32d02d44f44739def10b37d32f5e2d9f8ec9d3568107ab0be2` |
| Provisioned Data, unchanged in Recovery | `db1988cbc25a68c205da4068a00bf10f7c5f317da595a3db9dbb578da833d4db` |

Three repository lane mock cases, seven supplemental raw-scope mock cases
and nine supplemental outer-guard mock cases passed before boot. The actual
guard recorded 194 entry/continuous readings; minima were 5,713,854,464
bytes of available RAM, 2,651,058,176 bytes of temporary space and
9,108,758,528 bytes of workspace space. It returned zero after about
48 seconds without any surviving VM process. These are launch safeguards,
not an OS performance measurement.

This result does not qualify expanded UEFI/VirtIO, the full M5 firmware/bus
matrix, an installed desktop, physical hardware, default changes, resizing,
or any migration of an existing disk.
