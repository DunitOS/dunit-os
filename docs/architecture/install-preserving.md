# Preserving UEFI installation (legacy archive + DunitFS v2)

This is a distinct installer path for a standard, valid GPT disk with
512-byte logical sectors, using a fresh dedicated Dunit EFI System Partition.
It never reformats or writes an existing EFI System Partition, writes an MBR,
moves/shrinks an occupied partition, or installs BIOS boot stages.

The current path installs the legacy boot archive and a persistent DunitFS v2
System volume; it is **not** the opt-in protected PBC installed System/Data v3
profile. Native 4Kn formatting and Intel VMD/RST remain outside this support
claim. Successful QEMU UEFI/NVMe tests are not physical hardware qualification.

## Operator commands

From a live/default kernel terminal, inspect the device and preview a plan:

```
lsblk
install.dunit nvme0n1 --plan-free 10240
install.dunit nvme0n1 --plan-partition 7
```

Run only the preview corresponding to the desired operation. Size is MiB;
10240 MiB is 10 GiB. Free mode chooses the first fitting 1 MiB-aligned extent
in existing unallocated space; an optional start-LBA selects another fitting
candidate. Existing partition mode explicitly **destroys all files in that
partition**, retains its GPT index for the new Dunit System with a fresh
unique GUID, and splits off a new dedicated ESP. It refuses EFI, marked,
unknown/reserved and nonordinary data partition types, as well as a disk with
existing Dunit roles. An alignment prefix, if present, is displayed and
remains unallocated.

The read-only preview shows disk GUID, exact authorized LBA range, old
partition GUID (if replacing), new GPT slots/GUIDs/ranges and the warning.
Apply only after reviewing it:

```
install.dunit nvme0n1 --apply-plan --yes
```

A new or failed preview invalidates the previous one. Confirmation consumes
the retained exact plan and raw snapshot; changed disk geometry or any
changed original GPT/MBR byte rejects it. A retry requires a fresh preview.
Legacy `install.dunit <disk> --yes` remains the explicitly destructive
whole-disk path; do not use it to preserve existing partitions.

After completion, use the new DUNIT-ESP in the UEFI firmware's boot menu if
the firmware prioritizes another existing loader. No persistent firmware
boot-entry modification is performed by this installer. Existing installer
payload must match the boot profile.

## Transaction guarantees and limits

Both standard 128x128 GPT entry arrays, headers and protective MBR must be
valid and identical where applicable. Existing entries are retained as
exact raw bytes (in particular sparse slots, UTF-16 names and attributes),
rather than re-encoded from display strings. Only the two chosen GPT entries,
their containing table sectors, and header CRC fields may change; LBA0 is
never written by the preserving installer. Mounted DunitFS and duplicate
disk GUIDs are refused.

Resources are allocated before payload writes. The chosen ESP and filesystem
are written first, a transport durability barrier is required, the entire
ESP is read back and filesystem metadata is checked. The original metadata
is read again before publishing the backup GPT and then primary GPT, with
barriers and complete read-back verification. A failed GPT publication
attempts restoration of both original copies; the result distinguishes a
verified restoration from an uncertain one. It cannot restore overwritten
files inside an explicitly selected target partition. This is not a claim
of cross-firmware power-loss atomicity or automatic shrink/resize.

## Reproducible virtual-disk acceptance gate

```
python3 tools/test_preserve_install.py --iso build/microkernel.iso --accel tcg
```

Use a verified Minimal live ISO with the embedded matching installer payload,
QEMU, OVMF, mtools, mkfs.fat and xorriso. The test only creates fresh sparse
regular image files in its own work directory. It exercises two independent
12-GiB NVMe 512e fixtures, including an existing EFI FAT32 partition and two
neighbor FAT32 partitions with file witnesses. Both 10-GiB install modes must
boot directly from the installed disk, preserve their guest file and report
clean fsck. Offline checks compare the complete non-target usable ranges,
MBR, both GPT copies, every unchanged raw entry and the entire new ESP.
No-confirmation, protected-ESP, and intentionally stale-snapshot tests must
make no installer writes. The foreign ESP fixture holds files, not a second
bootable operating system, so this is not a claim of dual-OS firmware-menu
qualification on all machines.
