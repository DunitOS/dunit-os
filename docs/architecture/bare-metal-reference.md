# Bare-metal reference PC and run records

Use this guide to prepare BM0 and to record individual attempts in the physical
qualification matrix. Start with one machine that another operator can access
and identify. Give it a local reference name and record each firmware or
peripheral change as a new configuration. [Bare-metal roadmap](../../DUNIT_OS_BARE_METAL_ROADMAP.md#bm0--reference-system-and-test-setup)

## Select the candidate

| Area | What to check before a Dunit boot | What to confirm under Dunit |
| --- | --- | --- |
| Firmware and CPU | Prefer an x86_64 desktop with at least four logical CPUs and UEFI. Record the boot media, firmware version, Secure Boot state and available BIOS/CSM mode. Use a separate reference configuration for a legacy mode the primary machine lacks. | Actual Limine boot mode, readiness, interrupt progress and online/dispatch CPU counts. |
| Diagnostics | Find a physical or redirected 16550-compatible COM1 at I/O `0x3f8`. Prepare a second machine to capture `38400 8N1` before power-on. | Readable serial output through kernel and user-space readiness. Enter commands on the attached keyboard. |
| Input and display | Use an attached monitor and a directly connected PS/2 or xHCI HID boot keyboard. Record the separate pointer and actual ports used. | Visible Limine framebuffer, usable keyboard and pointer, and correct DWM interaction. Linux DRM and USB observations provide inventory hints. |
| Disk | Identify an expendable ATA LBA48 disk connected to AHCI with **512-byte logical sectors**. Match the hardware label and local inventory against the intended target. | AHCI discovery, selected disk identity, `fsync`, reboot readback and filesystem recovery. The current installed ESP starts a MemFS root from initrd and durable data mounts at `/persist`. |
| Optional wired tier | Identify `8086:100e` and prepare an isolated peer. Record the Linux IRQ/MSI assignment as a hint. | Legacy PIC at IRQ 10 or 11, production `netd` I/O and recovery. Similar PCI model IDs do not qualify the adapter. |

Keep non-test disks disconnected during the install and storage recovery rows.
Retain the actual media serial locally when confirming the target and put a
reference alias in shareable records. Physical disk writes and interruption tests
need the operator's explicit authorization under the repository contract.
[Contributor contract](../../.github/CONTRIBUTING.md#safety-and-compatibility)

## Capture the Linux inventory

From the repository on the running Linux candidate, collect the initial record
without root. Copy the final printed path into the local reference record.

```sh
receipt_dir=$(mktemp -d "${TMPDIR:-/tmp}/dunit-bm0.XXXXXX")
python3 tools/bare_metal_preflight.py > "$receipt_dir/linux-preflight.json"
printf '%s\n' "$receipt_dir/linux-preflight.json"
```

The collector reads model and firmware labels, EFI and CPU/clock state, PCI
IDs, COM1 and PS/2 candidates, connected DRM outputs and AHCI disk geometry.
It groups USB boot keyboard and boot mouse interfaces by device and records
the Linux xHCI controller and port route. A dotted route passes through a hub.
Use a direct-root-port candidate for the initial Dunit input checks.
Empty lists and `null` values mean Linux did not expose the corresponding
facts. Linux may list an unconfigured UART with type `0`, and an absent EFI
directory leaves firmware mode unconfirmed. The current Linux clocksource,
DRM driver or IRQ number cannot establish the corresponding Dunit path. Check
firmware settings, cables and device labels on the candidate. Review the JSON
and any logs before publication. [Collector](../../tools/bare_metal_preflight.py)

### UART-independent live boot

Use a normal release ISO with non-test disks disconnected. For the control run,
capture the active COM1 at 38400 8N1 and check the capture with
`tools/check_bare_metal_boot.py`. For a PC with no usable legacy transmitter,
record the exact model and observed firmware configuration. Cold-boot Minimal,
use the physical keyboard to run `exec /app/dufetch` and record visible output;
then cold-boot DWM, open Terminal and type with the same keyboard. An unplugged
serial cable alone does **not** make the transmitter busy. A visual/input
receipt without serial is not a pass of the COM1 evidence matrix.

The x86 writer drops the unfinished record if its transmit polling budget
expires, rather than waiting forever before framebuffer initialization. It
probes on later writes and resumes normal transmission when ready. An absent
or truncated log is not evidence that the kernel or GUI reached readiness.

### Delayed SATA link emulated regression (2027-01-01)

64 storage host tests passed, including six bounded-link controls. The native
release kernel passed two isolated Minimal BIOS QEMU TCG boots, one without an
ATA disk and one with a new 32 MiB regular-image AHCI disk. The attached
QEMU disk was identified as 65,536 sectors and `lsblk` listed `sda`; both
shells executed `/app/dufetch` with exit 0 and clean VFS handles. No required
markers were missing or forbidden markers hit. Simulated delayed PHY
sequences were host tests, not measured physical hardware timing.

### Delayed SATA link qualification

For the initial BM3 discovery row, cold-boot the release from separate live
media. Keep the system's non-test disks disconnected. Record the test ATA
disk's model, logical sector width, controller BDF, firmware/version and
whether the firmware uses staggered spin-up. The driver accepts only a link
that reaches DET=3, IPM=1. It samples an initially undetected port for a short
bounded period and gives a detected but not-active PHY the existing longer
poll budget. These early-boot poll counts do not guarantee a duration in
seconds. Offline, invalid/inaccessible and persistently inactive ports are
reported separately; no DMA is configured on those ports.

Record the original serial output and the output of the read-only information
commands `ahci`, `blk` and `lsblk` from the attached keyboard after two cold boots.
Match the discovered controller/port and capacity to the disposable test disk.
A link timeout is evidence of a failed discovery, not proof of an absent disk.
PHY reset, forced link wake, installation and physical write/recovery tests
remain separate; the observation loop does not add any of those operations.

### PCI inventory on larger systems

The fixed 64-entry `lspci` diagnostic view reports both total and stored
functions; an excess is not a supported limit on driver discovery. A boot
with more directly addressable functions records
`[PCI] diagnostic snapshot truncated; discovery uses complete scan`. The
drivers then use the existing bounded PCI config-space enumeration rather
than the shortened cache. On a reference machine with a larger PCIe topology,
record both counts, then independently verify that the expected storage, USB
and network controllers appeared in their own driver logs. A scan does not
establish working I/O. Additional segments, ECAM-only routes and Intel VMD
are separate scope and are not enabled by this fallback.

### Large PCI topology emulated regression (2027-01-01)

The native release kernel passed two isolated Minimal BIOS QEMU TCG boots.
The ordinary q35 fabric detected six functions and retained the cache path;
`/app/dufetch` returned 0. A q35 fabric with 64 PCIe root ports and i8042
explicitly disabled detected 71 functions; the diagnostic snapshot was
truncated, but xHCI `40:00.0` was found and its USB boot keyboard bound.
The keyboard typed both Calculator sessions, yielding 222, 143 and 371,
including Shift, Backspace and recall. All processes exited 0 with clean
VFS handles. All required markers and no forbidden markers were observed.
This does not qualify PCI segments other than the directly addressable
segment, firmware resource allocation on real PCs, or UEFI boot.

## Reference record template

Copy this record into the local evidence directory. Give unknown values an
explicit `unknown` and update them only when observed.

```markdown
# Reference configuration <local alias>

- Inventory UTC and operator
- Machine vendor/model and board revision
- CPU model, microcode, sockets/cores/threads and enabled logical CPUs
- RAM size and topology
- Firmware vendor/version, selected firmware mode and Secure Boot state
- SATA, IRQ routing and other relevant firmware settings
- Boot media type and selection path
- COM1 connector or redirection and capture setup
- Monitor, connector, keyboard and pointing devices
- PCI BDF/vendor/device/subsystem IDs for AHCI, display, xHCI and optional NIC
- Disposable disk alias, model, logical sector size and byte capacity
- Isolated network peer setup, when applicable
- Linux preflight JSON path and SHA-256
- Recovery media and the last checked recovery procedure
```

## Attempt record template

Use one record per physical attempt. Preserve the original failure separately
when rerunning a row. Keep QEMU receipts in their own environment series.

```markdown
# <BM stage and scenario> attempt <ID>

- Reference configuration alias and UTC
- OS commit, source snapshot or dirty-patch SHA-256, and toolchain revisions
- Edition/profile and exact image SHA-256
- Intended boot entry, kernel arguments and power-on/restart method
- Test procedure, expected observations and timeout
- Observed firmware mode, device paths and result
- Verdict (pass, fail, or not run)
- Last serial marker, missing/forbidden assertions and observed failure symptoms
- Full capture path and SHA-256, optional screenshots, content hashes and counters
- Recovery observation and any next attempt ID
```

Hash the actual ISO file and retained evidence. Verify the media label, record
any modifications to the boot configuration and avoid publishing disk serials,
MAC addresses or operator-private details in shared receipts.
