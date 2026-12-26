# Dunit OS bare-metal roadmap

Qualify a reproducible x86_64 configuration for the Minimal and DWM editions.
The first target is a named reference PC with an observable boot, usable
keyboard and desktop, and recoverable AHCI persistence. Add wired networking
on a matching reference adapter. Record the exact scope of every result.

Source review, 5 December 2026. The qualification stages below are open. The
repository documents host and QEMU runs. Physical pass claims require a
dated receipt for the named machine and firmware configuration.

The [technical roadmap](DUNIT_OS_TECHNICAL_ROADMAP.md) tracks driver and OS
features. The [performance roadmap](DUNIT_OS_PERFORMANCE_ROADMAP.md) defines
workload and measurement contracts. The [platform roadmap](DUNIT_OS_PLATFORM_ROADMAP.md)
tracks installed root, runtime and GPU milestones. This roadmap owns physical
execution, qualification receipts and the published hardware support scope.

| Stage | Scope | Prerequisites |
| --- | --- | --- |
| BM0 | Reference system, boot media and evidence capture | — |
| BM1 | Minimal and DWM live boot and recovery entry | BM0 |
| BM2 | Interrupts, clock, memory and application dispatch | BM1 |
| BM3 | AHCI and NVMe installation, persistence and storage recovery | BM1 |
| BM4 | Framebuffer, keyboard, pointer and desktop | BM1 |
| BM5 | Wired networking and service recovery | BM1, BM2, matching NIC |
| BM6 | Mixed workload, soak and performance | BM2–BM4, BM5 for network scenes |
| BM7 | Release qualification and hardware support scope | BM1–BM6 within the scope claimed |

## BM0 — reference system and test setup

- [ ] Pin one repeatably available physical machine. Prefer a native x86_64
  desktop with at least four logical CPUs, AHCI SATA, firmware graphics and
  a 16550-compatible COM1 at `0x3f8` or a serial-over-LAN path to that UART.
  Use PS/2 or a directly connected xHCI HID boot keyboard. Record the keyboard
  and pointer paths separately. Reserve a separate legacy BIOS/CSM machine if
  the primary machine cannot boot in both firmware modes.
- [ ] Prepare both release ISOs as described in [image builds](docs/build-images.md).
  Record the media type and how firmware selects it. Record a successful
  firmware boot from hybrid USB media separately from any kernel USB device
  support. Capture serial output on a second machine at 38400 baud, 8N1. Use
  a directly connected keyboard for guest input. Record the monitor, connector
  and observed framebuffer geometry. [ISO build](Makefile)
- [ ] Use a disposable SATA disk whose model, serial and capacity can be
  verified independently. Disconnect non-test disks for installation, recovery
  and diagnostic boots. Physical disk writes and interruption tests require
  explicit operator authorization. Storage smoke images can modify media during
  startup. Use a release image for the initial live-boot matrix. See the
  [repository contributor contract](.github/CONTRIBUTING.md#safety-and-compatibility).
- [ ] For the wired network tier, reserve an isolated Ethernet link and a peer
  supplying deterministic DHCP, DNS, TCP and HTTPS endpoints. Identify an
  Intel 82540EM (`8086:100e`) interface and check that the board exposes legacy
  PIC IRQ 10 or 11 for its reference interrupt run. Record the actual supported
  controller and its INTx or polling mode for each additional board.
  [NIC discovery](kernel/src/drivers/net.rs), [packet binding](kernel/src/drivers/net/packet.rs)
- [ ] Record separate laptop configurations across the MSI Modern 15 line.
  Capture PCI, ACPI, HDA codec and namespace identifiers for each Intel or
  AMD revision under test. [Modern 15 qualification](docs/architecture/bare-metal-msi-modern-15.md)

**Exit.** A second operator can reproduce the inventory, start capture before
power-on, identify the test disk, select a known-good external recovery image
and rerun a named configuration from its recorded inputs.

### Linux candidate preflight

On a Linux installation or live session on the candidate machine, run the
[read-only collector](tools/bare_metal_preflight.py) as an ordinary user:

```sh
python3 tools/bare_metal_preflight.py
```

Save the JSON with the BM0 inventory. It reports Linux-visible EFI, CPU and
clock state, COM1 and PS/2 candidates, boot keyboard and mouse interfaces on
xHCI, PCI controllers and attached AHCI disk geometry. `null` and empty lists
indicate unavailable or unobserved facts. Confirm the firmware mode and
framebuffer when booting Dunit. The laptop inventory also records NVMe
namespaces, VMD, I²C-HID bindings, audio codecs and wireless candidates.
For the `8086:100e`
adapter, Linux IRQ and MSI data describe the current Linux assignment. Dunit's
PIC route still needs a physical check at IRQ 10 or 11.

Inspect the physical serial connection and PS/2 devices, identify the disposable
disk independently and record the remaining firmware and inventory details
below. The collector omits disk serials, MAC addresses and hostnames. Use the
[reference guide and run records](docs/architecture/bare-metal-reference.md)
when deciding whether a candidate is ready for BM1.

### Required evidence

Record the OS revision, dirty patch or source hash, musl/TinyCC revision,
toolchain and build profile, image SHA-256, exact boot entry and kernel command
line. Record board model and revision, CPU model and microcode, RAM size and
topology, PCI vendor/device/subsystem IDs, firmware version and mode, Secure
Boot state, SATA and IRQ routing settings, enabled CPU count and relevant
peripheral models. For media use the model, capacity, logical sector size and a
local identifier. Redact public serial numbers and MAC addresses as needed.

Record the procedure and observed outcome alongside the full serial capture,
screenshots or external video where relevant, timeouts, workload output and
content hashes. For each row record `pass`, `fail` or `not run`, and link the
receipt or failure. On failure record the last marker, physical symptoms,
recovery path and whether the exact case repeats. Preserve failures and reruns
under separate records. A QEMU CI log can supply assertions for a physical
procedure. Its pass status applies to its emulated environment.

## BM1 — live boot and recovery entry

- [ ] On the UEFI reference configuration, boot Minimal and DWM from the
  prepared release media. For each edition complete two cold boots and one
  warm restart, recording the actual firmware mode. Repeat the matrix on the
  BIOS/CSM configuration before advertising that route. Use the platform's
  supported reset or shutdown mechanism and record which one was used.
- [ ] Check the Limine handoff, HHDM, memory map, boot framebuffer and initrd in
  serial output. Minimal must reach `[TERM-007] Starting main loop` and return
  successfully from `/app/dufetch`. DWM must reach `gui_server: desktop ready`,
  draw a visible desktop and accept input. Apply panic and unexpected fault checks
  from the [Minimal](tools/minimal_markers.json) and [DWM](tools/dwm_release_markers.json)
  contracts to the full capture.
- [ ] Validate booting the external Minimal recovery image with the installed
  disk absent. For a failed DWM launch on a disposable test setup, capture its
  failure from power-on and use external Minimal to reach an interactive
  recovery shell.

Check a full COM1 capture from one power-on through the observed session. For
Minimal, enter `exec /app/dufetch` using the attached keyboard. Select the
expected firmware and edition in the checker and record visible output and
physical input separately. [COM1 checker](tools/check_bare_metal_boot.py)

```sh
python3 tools/check_bare_metal_boot.py --firmware uefi --edition minimal capture.log
```

For a failed boot, use the [recovery procedure](docs/architecture/bare-metal-recovery.md)
to retain the failure and collect a separate recovery record.

**Exit.** Every required boot row reaches usable Terminal or DWM within its
recorded timeout, with no unexplained stalls, panics or user faults. A firmware
mode missing from the evidence remains unqualified.

## BM2 — interrupts, clock, memory and application dispatch

- [ ] Record the legacy PIC, PIT and local APIC paths actually used, `[SMP] apic_mode=`,
  firmware-reported CPU count, `[SMP] hardware_online=` and
  `[SMP-DISPATCH] dispatch_cpus=`. Compare a diagnostic `smp=off` row with the
  supported SMP configuration. Record `xapic-mmio`, `x2apic-msr` or
  `not-configured` as reported by the HAL. [APIC selection](kernel/src/arch/x86_64/mp.rs)
- [ ] Verify PIT tick progress while idle and under I/O load, local APIC
  timer/IPI acknowledgement on each online CPU, rescheduling across CPUs and
  prompt idle wakeup. Record HPET detection or PIT fallback, monotonic progress
  across CPUs, and wall-clock drift against an independent reference over a
  declared interval. Verify the fallback on a configuration where HPET is
  absent or can be disabled. Report the source, resolution and timer events
  separately. [Clock](kernel/src/clock.rs), [SMP](docs/performance/smp.md)
- [ ] Run the process/thread overlap and teardown workload with checked output,
  faults only where declared, and repeatable resource reclamation. Exercise
  cross-CPU VM/TLB invalidation, shared memory, allocation pressure and remote
  stop. Record enabled CPU/core topology. Extend x2APIC or additional CPU
  topologies only on measured rows. [SMP overlap assertions](tools/smp_overlap_markers.json)
- [ ] Record which entropy sources are available and which actually contribute
  during boot and reseed on the reference CPU. Exercise the native random API
  and record the fallback behavior when hardware samples are unavailable.
  Treat entropy source assessment as a separate gate for cryptographic claims.
  [Entropy implementation](kernel/src/entropy.rs)

**Exit.** The planned topology reaches the expected dispatch count. Useful
workers overlap across CPUs, timer/wakeup and clock assertions pass, and
teardown returns the resources within the workload's declared bounds.

## BM3 — AHCI installation, persistence and recovery

- [ ] Select an ATA LBA48 disk with 512-byte logical sectors on an AHCI
  controller. Record its PCI ID, DMA address width and disk identity. Verify
  discovery and the selected target before issuing writes. Check actual file
  read/write and flush completion on a mounted DunitFS `/persist`.
  [AHCI driver](kernel/src/drivers/ahci.rs)
- [ ] Install to the confirmed disposable target with the selected firmware
  mode. Remove live media and boot from the disk. Verify `/persist` automount
  and the installed ESP/initrd path. Exercise create, rename, unlink, `fsync`
  and configuration persistence. Compare known content and configuration hashes
  after a warm restart and a complete power-off/start. Clean `fsck.dunit`
  output and repeatable reads are required after both.
  [Installed boot assertions](tools/m8_installed_profile_markers.json)
- The QEMU legacy VirtIO disk booted in SeaBIOS and then OVMF with the ISO
  detached. The guest verified the 128 KiB file from the first boot and
  reported a clean filesystem. The physical reference checks follow the
  device and firmware matrix above. [VirtIO installation](tools/m7_installer_virtio_markers.json) ·
  [Disk boot harness](tools/qemu_test.py)
- [ ] Exercise disk-full and the degraded read-only path with a disposable
  fixture. For controlled interruption tests, retain independently verified
  old/new committed data and the exact interruption point. Exercise the
  documented commit-boundary cases. After restart check that the outcome is a
  valid old or new generation, intact survivors are readable and degraded
  volumes reject writes. Boot external recovery media with an unbootable
  test installation and record the repair or recovery outcome.
  [Filesystem assertions](tools/m5_fsck_markers.json)
- [ ] In a separate storage recovery row, use a controlled diagnostic on the
  physical AHCI controller to verify completion timeout, late completion and
  confirmed engine stop. Check that DMA backing retires once after confirmed
  stop and stays quarantined when the controller cannot confirm quiescence.
  Check that subsequent transfers fail safely in the quarantined state.
  Add a separate VirtIO row if the reference scope includes a physical
  implementation. [Storage recovery evidence](docs/performance/op3-verification.md#acceptance-runs)
- [ ] Add a separate installed-root row when M5/P2 ships. Prove that the
  installed system volume supplies root, `init`, services and applications
  with live media removed and without those payloads in the boot initrd.
  [M5 acceptance](DUNIT_OS_TECHNICAL_ROADMAP.md#m5--installed-root-provisioning-and-recoverable-storage)
- [ ] Qualify a directly enumerated NVMe namespace on a named laptop.
  Confirm logical sector geometry and readback on disposable media. On a
  writable 512-byte namespace, install with explicit confirmation and select
  its ESP in UEFI with the live media removed. Verify `/persist` and fsck after
  warm restart and power-off/start. The emulated NVMe installation and cold
  boot passed under OVMF. A separate 2 TiB emulated namespace exercised the
  install and mount rejection paths with 512 MiB of guest RAM.
  [NVMe driver](kernel/src/drivers/nvme.rs) · [QEMU install checks](tools/test_nvme_install.py) ·
  [Allocation failure suite](tools/test_dunitfs_memory.py)

**Exit.** Installation boots from the test disk, persistence hashes survive
both restarts, and the recovery matrix records the correct verdict and write
behavior for every case exercised. The initial persistence claim covers
`/persist` with the ESP/initrd boot path and MemFS root.

## BM4 — display, input and desktop

Use the [physical desktop scene](docs/architecture/bare-metal-io.md#bm4-desktop-and-input)
for the operator checks below.

- [ ] Verify the physical Limine framebuffer in BIOS and/or UEFI GOP as
  applicable. Record backend, resolution, pitch, pixel format, display and
  connector. Exercise repaint and scrolling on the actual mode, clear glyphs,
  pointer clipping and clean compositor teardown. The fixed Limine backend
  exposes one mode and rejects runtime mode changes.
  [Display backend](kernel/src/drivers/display/mod.rs)
- [ ] Exercise PS/2 keyboard press/release, modifiers, repeat, terminal typing
  and shortcuts. Exercise PS/2 pointer motion, each button and wheel where
  available, drag, and edge/corner resize. Open Terminal, Files and Calculator
  through DWM, check visible results and verify the shell still responds after
  closing and relaunching clients. Capture representative frames and record any
  mismatch between serial progress and displayed content.
- [ ] Qualify a named xHCI HID boot keyboard connected directly at power-on.
  Record the controller and USB identifiers, endpoint binding and actual input
  in Minimal and DWM. Run a separate row with an xHCI mouse or tablet and
  verify both devices. For a composite keyboard and pointer, use the same
  port and verify that both reports come from one xHCI slot with distinct
  endpoint IDs. The current path accepts one USB boot keyboard system-wide.
  Hubs, hotplug and USB mass storage require their own acceptance.
  [xHCI driver](kernel/src/drivers/usb/xhci.rs) · [QEMU keyboard assertions](tools/usb_keyboard_markers.json)
- [ ] Qualify the built-in I²C-HID touchpad on a ThinkPad X390 in UEFI Minimal
  and DWM. Record the ACPI and PCI binding, HID report mode and input counters.
  Verify pointer movement, button press and release, and two-finger scrolling.
  Repeat with a directly connected xHCI mouse present at boot and exercise
  each pointer in turn. [X390 input procedure](docs/architecture/bare-metal-io.md#i2c-hid-touchpad-on-thinkpad-x390)

**Exit.** A user completes the interactive scene at the confirmed firmware mode
and resolution. Support claims identify the exact input devices and backend.
VirtIO-GPU/Bochs results remain in their QEMU scenarios unless a corresponding
physical implementation is qualified.

## BM5 — wired networking and service recovery

Use the [wired test matrix](docs/architecture/bare-metal-io.md#bm5-wired-interface-and-application-io)
to record the release and diagnostic image rows.

- [ ] With the matched 82540EM, exercise production
  `netd` on the isolated link. Verify link state, correct peer MAC/IP,
  bidirectional frame traffic and ring progress in the reported queue mode, DHCPv4 acquisition,
  DNS and checksum-verified TCP payloads. Verify the boot-catalog NIC index and
  record the exact client grant and image overlay used for application I/O.
  Use a separate fixture row for tests requiring diagnostic clients or policy
  overrides. Include IPv6 and local HTTPS when claiming those profiles. HTTPS
  requires a test trust root and a valid boot UTC reading.
- [ ] Disconnect/reconnect the physical link and exercise `netd` restart with
  active sockets. Verify defined old-socket errors, fresh usable connections,
  bounded queues and DMA cleanup after proven device stop. If the stop state is
  uncertain, verify quarantine and visible failure before rediscovery. Retain
  peer captures, guest counters and full serial output.
  [Packet queue](docs/network/native-packet-queue.md), [acceptance assertions](tools/net_acceptance_markers.json)
- [ ] Qualify the 82544GC, 82545EM, 82574L and RTL8139 paths on named devices.
  Record PCI and subsystem IDs, MAC/link state, interrupt routing or polling
  and the result of a cold boot and a supervised service restart.
  Apply the same physical checks to the RTL8168H XID `541` on the MSI A520M-A PRO.
  [Controller matrix](docs/network/native-packet-queue.md#ethernet-controllers)
- [ ] Extend the wired matrix with additional RTL8168 revisions, RTL8125,
  Intel I21x/I22x and named USB Ethernet adapters. Record the exact chip
  and revision before declaring compatibility.

**Exit.** Production application I/O and the declared recovery cases succeed
on the pinned adapter and route. A matching PCI ID and valid MAC establish
discovery. Qualify polling where a validated driver offers it.

## Wireless qualification

- [ ] Pin a ThinkPad X390 and MSI Modern 15 by exact WLAN PCI/subsystem IDs
  and UEFI version. Start with the X390 AX200 and MSI AX201 variants to qualify
  the Intel Gen2 transport. Record the corresponding row for an AC 9560 or
  MediaTek variant separately.
- [ ] On AX200 and AX201 Qu/QuZ record `[WIFI] Gen2 ALIVE api=77`,
  `[WIFI] Gen2 NVM version=...` and `[WIFI] Gen2 stop: DMA retired` from the
  diagnostic image based on the Minimal profile.
  [Firmware probe](docs/network/wifi-station.md#intel-gen2-firmware-probe)
- [ ] Boot the passive scan diagnostic on the same adapters. Record the
  regulatory profile, channel list and `[WIFI] Gen2 BSS` observation for
  the known 2.4 GHz lab AP. Check the BSSID and channel against the AP.
  [Passive scan](docs/network/wifi-station.md#passive-scan)
- [ ] On each device record firmware authentication and ALIVE, RF kill,
  the observed SSID and BSSID, successful association and verified WPA2
  exchange, DHCP and bidirectional application traffic. Disconnect the
  isolated AP, reconnect and verify new link and IP state through the
  native management command. [Wireless matrix](docs/network/wifi-station.md)

## BM6 — soak and performance

- [ ] Run a base scene for at least 10 minutes and a mixed scene for at least
  two hours. Include steady Terminal/DWM interaction, competing CPU workers,
  IPC and storage I/O; add traffic for the network tier. Check app outputs,
  post-scene responsiveness, file hashes and resource accounting. Set limits
  on permitted jitter and final resource growth before the run.
- [ ] Use the [performance measurement contract](DUNIT_OS_PERFORMANCE_ROADMAP.md#measurement-contract)
  for fixed-work comparisons. Record the machine's power policy, clock/thermal
  conditions, CPU definitions (physical cores versus SMT), display/effects and
  storage setup. Collect warmed repeats with raw wall/CPU times, tail latencies,
  delivered frame cadence and memory/RSS. Track input-to-publication as guest
  telemetry. Claim input-to-photon only with measured physical scanout evidence.
- [ ] Apply regression budgets on comparable configurations and compare only
  equal work and image quality. Keep physical series distinct from KVM/TCG
  series. Mark unmeasured counters or topologies explicitly and keep goals
  pending until the declared scenes and budgets are met.

**Exit.** Reproducible measurements, hashes and serial output exist for the
declared workload. Both soak durations complete without unexpected faults,
deadlocks, hangs, corruption or unbounded growth. Performance claims cite the
fixed configuration, scene and raw repeats.

## BM7 — release qualification and support scope

- [ ] Publish the named reference machine with passed firmware/image/storage,
  input/display and optional network rows. List known failures and untested
  routes. Link source/image hashes, procedures and dated physical receipts
  for the release candidate. Repeat the affected rows after changes to firmware,
  image composition, kernel drivers or boot/runtime contracts.
- [ ] Verify the operator can restore the known-good release and access durable
  test data after a failed boot. Confirm real reboot behavior independently of
  guest log messages. For reboot, record the firmware-advertised ACPI reset
  register or the legacy fallback used. Current `poweroff` uses emulator-specific
  ports. Claim physical soft-off only after a hardware path is implemented and observed.
  [Recovery procedure](docs/architecture/bare-metal-recovery.md) · [Power controls](kernel/src/power.rs)
- [ ] Make extension rows for firmware routes that need I/O APIC or MSI/MSI-X,
  additional USB classes, 4Kn SATA, NVMe, Wi-Fi, audio, native GPU acceleration,
  Secure Boot and suspend/resume as relevant code and hardware become available.
  Initial qualification applies to named configurations and observed devices.

**Exit.** Another operator can reproduce the passing configuration, boot and
recover it with the published artifacts, and trace each support claim to its
matching physical evidence. QEMU release gates continue to apply under the
[image release contract](docs/build-images.md#release-publication).
