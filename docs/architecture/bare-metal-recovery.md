# Bare-metal boot recovery

Use this procedure to diagnose a failed live or installed boot and return to a
known-good Minimal environment. Keep the failed attempt and the recovery boot
as separate records. [BM1 live boot](../../DUNIT_OS_BARE_METAL_ROADMAP.md#bm1--live-boot-and-recovery-entry) · [BM7 release qualification](../../DUNIT_OS_BARE_METAL_ROADMAP.md#bm7--release-qualification-and-support-scope)

## Capture the failure

1. Start a new COM1 capture on a second machine before power-on. Set the
   receiver to `38400 8N1` and observe the candidate machine's local display
   and keyboard. COM1 at `0x3f8` carries Dunit's diagnostic output. Use the
   attached keyboard to enter commands. [Boot UART](../../kernel/src/arch/x86_64/boot.rs) · [Reference run record](bare-metal-reference.md#attempt-record-template)
2. Record the image SHA-256, intended firmware mode, exact boot entry, whether
   the installed test disk is attached, and the timeout. Preserve the whole
   capture, including the last marker, any panic or fault, and what appeared
   on the physical display. [Image profiles](../build-images.md)

| Last observation | What to check and record |
| --- | --- |
| No `[BOOT] START` | Note whether firmware offered the expected medium and whether Limine appeared. Check the COM1 connection and capture settings. A silent capture leaves kernel entry unconfirmed. |
| `[BOOT] START` through `[BOOT] kernel handoff START` | Record `[BOOT] firmware=`, HHDM, memory-map, framebuffer and initrd markers. Save the first failure and whether `[KERNEL] START` followed the handoff. |
| `[KERNEL] START` before readiness | Record the last subsystem marker and any `[PANIC]` or `[USER-FAULT]`. For DWM, distinguish `[GUI] launching /app/init` from `gui_server: desktop ready`. |
| Readiness with a blank screen or dead input | Record serial, visible output and keyboard observations independently. A serial marker establishes guest progress. Only a physical interaction establishes working display and input. |

## Boot external Minimal

1. Use a previously checked `dunit_minimal.iso` on external media. Compare
   its SHA-256 with the reference record and select its firmware boot entry.
   For the independent recovery boot, power down the test machine before
   disconnecting the installed test disk. Keep all unrelated disks detached.
2. Start a fresh COM1 capture before powering on. Record the actual firmware
   mode, the visible Terminal prompt and input from the attached keyboard.
   Enter `exec /app/dufetch`. Observe the displayed result, the serial exit
   code and the clean VFS handles marker. [Minimal release contract](../../tools/minimal_markers.json)
3. On the capture host, check the log for that one boot. Use `bios` for an
   expected legacy boot and `dwm` when checking a DWM attempt.

   ```sh
   python3 tools/check_bare_metal_boot.py --firmware uefi --edition minimal capture.log
   ```

   Retain the JSON verdict alongside the capture. Record the visible prompt,
   displayed command result and physical input in the attempt record.
   [COM1 checker](../../tools/check_bare_metal_boot.py)

## Inspect known test data

Use a separate attempt with the single identified disposable disk attached
and boot the same external Minimal release. Use release media for recovery.
Storage smoke images can format a Dunit partition during startup.
[Storage smoke path](../../kernel/src/fs/dunitfs.rs)

Run these commands in Minimal Terminal and capture their displayed results.

```text
ahci
blk
lsblk
exec /app/fsck_dunit
```

`ahci` shows driver status, `blk` reports device geometry and mode, and `lsblk`
lists discovered GPT partitions. `fsck_dunit` scans on-disk metadata without
repairing it. Its exit codes are `0` for clean, `1` for degraded, `2` for
unrecoverable and `3` for a missing partition or native error. The checker
selects the first GPT Dunit System/Data partition. Automount selects the
first candidate it can load. Correlate the results only when the intended
partition is the sole Dunit candidate. [Terminal diagnostics](../../kernel/src/shell.rs) · [Filesystem selection](../../kernel/src/fs/dunitfs.rs) · [Checker verdicts](../../userspace/system_apps/fsck_dunit/src/main.rs)

After `[DUNITFS] auto-mounted ... at /persist` identifies the expected disk,
use `ls /persist` and read a preselected test file with `cat`. Compare its
displayed content with the attempt record. `[DUNITFS] degraded read-only mount`
means intact files may still be readable. Record the generation and dropped
nodes from the log and leave the disk unchanged. A healthy volume may mount
writable, so keep the procedure to the inspection commands above.

The current installed boot reads the kernel and initrd from the ESP and
populates the MemFS root. DunitFS mounts separately at `/persist`. Record
the firmware boot source, the initrd markers and the persistent data readback
as distinct observations. [Installed profile markers](../../tools/m8_installed_profile_markers.json) · [Installed-root milestone](../../DUNIT_OS_PLATFORM_ROADMAP.md#p2--installed-disk-root-demand-paging--memory-scalability)

## Verify a recovery restart

Start a new capture before using the test machine's documented restart method.
Record the method and the visible firmware-to-Terminal sequence.
`[POWER] reboot requested` reports the kernel request. The subsequent
`[POWER] reboot method=` records show whether Dunit attempted the ACPI FADT
System I/O reset register or a legacy fallback. Confirm that the machine
actually resets. In QEMU, the reboot test requires a guest-reset event before
the harness exits. Guest `poweroff` targets emulator ports. Physical soft-off
requires separate hardware evidence. [Power controls](../../kernel/src/power.rs) ·
[QEMU reboot contract](../../tools/m6_reboot_markers.json)

BM7 recovery evidence includes the preserved failure, the independently booted
known-good release and the observed test-data readback when storage is in scope.
Use the reference record to link each capture to its image and configuration.
