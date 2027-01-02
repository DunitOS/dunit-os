# MSI Modern 15 driver qualification

Record each tested MSI Modern 15 configuration by its model suffix, BIOS
version and device identifiers. The Dunit OS drivers select controllers by
PCI class and ID or by the firmware's ACPI binding. Start with the Minimal
live image in UEFI mode, then repeat the input and sound checks in DWM.
[Bare-metal roadmap](../../DUNIT_OS_BARE_METAL_ROADMAP.md)

## Published Linux inventories

These records identify variants and devices for the physical test matrix.
Components can vary within a model suffix.

| Model | I²C input | Onboard audio | Wireless and NVMe in the recorded configuration | Source |
| --- | --- | --- | --- | --- |
| A10M | Intel `8086:02c5/02c6/02e8`, Elan `CUST0001` | Record codec on the test unit | Record PCI IDs on the test unit | [Linux probe](https://linux-hardware.org/?probe=9ef27b2231) |
| A11M | Intel `8086:a0e8` | Intel `8086:a0c8` DSP/HDA | AX201, Kingston `2646:500d` | [Linux probe](https://linux-hardware.org/?probe=db01021d47) |
| B12M | Intel `8086:51e8`, Elan HID-over-I²C | Intel `8086:51c8` DSP/HDA, Realtek ALC256 | AX201, Phison `1987:5013` | [PCI](https://linux-hardware.org/?probe=e610ebae65&log=lspci) · [Audio](https://linux-hardware.org/?probe=e610ebae65&log=dmesg) |
| B13M | Intel `8086:51e8/51e9` | Intel `8086:51ca` DSP/HDA | Intel CNVi `8086:51f1`, Micron `1344:5413` | [Linux probe](https://linux-hardware.org/?probe=3d9767b24d&log=lspci) |
| B5M | Record the ACPI controller and HID IDs on the test unit | AMD HDA `1022:15e3`, AMD ACP `1022:15e2` | MediaTek `14c3:0608`, Kingston `2646:500f` | [Linux probe](https://linux-hardware.org/?probe=edf62d9f68) |
| B7M | `AMDI0010:03`, Synaptics `06cb:cebd` | AMD HDA `1022:15e3`, Realtek ALC256, AMD ACP `1022:15e2` | MediaTek `14c3:0608`, Micron `1344:5413` | [PCI](https://linux-hardware.org/?probe=2c7f48c9ad) · [ACPI and audio](https://linux-hardware.org/?probe=2c7f48c9ad&log=dmesg) |

For later F and H models, record the observed controller IDs against the
driver tables. The Intel table includes profiles for mobile Alder/Raptor Lake,
Meteor Lake-P and Arrow Lake-H, as well as Comet Lake-LP and Tiger Lake-LP.
[Intel controller profiles](../../kernel/src/drivers/i2c/designware.rs) ·
[Linux reference](https://github.com/torvalds/linux/blob/v6.18/drivers/mfd/intel-lpss-pci.c)

## Inventory and live checks

Run the read-only collector from a Linux installation or live session on
each laptop. Save the output with its firmware and image SHA-256 receipt.

```sh
python3 tools/bare_metal_preflight.py > modern15-preflight.json
```

- **Display and keyboard.** Record the Limine framebuffer mode and test the
  built-in keyboard. Repeat with a directly attached USB keyboard and pointer
  and record the xHCI binding. [Desktop procedure](bare-metal-io.md#bm4-desktop-and-input)
- **Touchpad.** Run `touchpad`. Record the PCI function or ACPI MMIO source,
  HID VID:PID and report mode. Verify movement, buttons and two-finger scroll
  with the USB pointer unplugged, then repeat with both present. The AMD path
  supports statically bound `AMD0010` and `AMDI0010` controllers with direct
  MMIO. `AMDI0019` requires PSP arbitration. Dynamic ACPI resources and split
  PTP reports require separate coverage. [Input driver](../../kernel/src/drivers/i2c/mod.rs) ·
  [AMD ACPI IDs](https://github.com/torvalds/linux/blob/v6.18/drivers/acpi/acpi_apd.c)
- **Storage.** Run `blk` and `lsblk` and record `nvme0n1` geometry. The first
  compatible direct PCI NVMe namespace supports 512- or 4096-byte sectors
  and writes with FUA. The installer accepts a writable 512-byte target for
  UEFI boot and DunitFS at `/persist`. Qualify installation and writes on
  confirmed disposable media. VMD enumeration remains open.
  [Driver](../../kernel/src/drivers/nvme.rs) · [QEMU install checks](../../tools/test_nvme_install.py)
- **Audio.** Record `pci.audio` and `hda_codecs`. Run `audio` and `audio test`
  and record analog speaker and headphone results separately. The HDA driver
  probes the legacy analog path on Intel `8086:a0c8/51c8/51ca` with class
  `040100` and prefers the integrated AMD `1022:15e3` over discrete GPU HDMI.
  SOF DSP, SoundWire, AMD ACP and digital microphone capture remain open.
  [Playback procedure](bare-metal-io.md#intel-hda-playback)
- **Wireless.** Record `pci.wifi_candidates` with subsystem IDs for Wi‑Fi.
  In the diagnostic Live image, `wifi-report` (when available) reports cached
  PCI identity and registered drivers without a scan or association. On older
  images use `lspci` and `devs`; see [Terminal network diagnostics](../network/terminal-diagnostics.md).
  Dunit can identify the Intel CNVi profile and validate its candidate TLV
  container from the boot archive. Radio bring-up and connection tests are
  pending for Intel and MediaTek. [Wi-Fi matrix](../network/wifi-station.md#physical-targets)

## Verification records

On 8 December 2026, the NVMe suite booted Minimal in UEFI QEMU with both
512-byte and 4096-byte namespaces. It checked seeded reads, one-sector
writes, the final accessible LBA and rejection past the end. Comparison
of each test image after shutdown confirmed the exact changed sector.
The 512-byte DunitFS test wrote a file on `/persist`, remounted the same
namespace after a fresh boot with HPET disabled, and read the saved file.
[QEMU suite](../../tools/test_nvme.py)

On 10 December 2026, the developer Terminal ISO installed to a 512-byte
NVMe namespace in QEMU. OVMF booted the installed disk with the ISO removed.
The guest recovered the test file from `/persist` and reported clean fsck.
Attempts without `--yes` and with 4096-byte logical sectors each preserved
the disk image SHA-256. [QEMU install suite](../../tools/test_nvme_install.py)

The DWM release reached the desktop in UEFI QEMU with a direct NVMe device
attached. Its terminal listed the namespace and ran the touchpad diagnostics.
The emulated HDA output captured two stereo 440 Hz tones. A separate Minimal
boot exercised 512-byte reads from AHCI and VirtIO and mounted the AHCI
DunitFS volume. [HDA suite](../../tools/test_audio_playback.py)

Record physical results by model, firmware, controller and image. The
Modern 15 physical checks remain open. [Attempt record](bare-metal-reference.md#attempt-record-template)
