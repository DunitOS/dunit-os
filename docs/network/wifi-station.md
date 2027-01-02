# Wi-Fi station and adapter qualification

[wifi-core](../../userspace/wifi-core/src/lib.rs) implements the station
protocol for infrastructure networks using legacy rates on 2.4 and 5 GHz.
It parses beacons and probe responses, selects Open or WPA2-Personal
with CCMP-128, exchanges authentication and association frames, and
translates data between 802.11 and Ethernet II. The radio transport provides
channel, signal level, FCS-validated MPDUs and acknowledged TX completions.

WPA2 checks the AP's RSNE and EAPOL-Key MIC before installing the PTK and
GTK. `Station::association()` exposes the AP and AID as soon as the
association response is accepted, so a driver can configure the radio
during WPA2 setup. `Station::link()` reports the open data port after M4 is
acknowledged. Duplicate M3
messages receive an M4 without restarting the packet number. Group rekey
changes the GTK and retains the PTK. Frames encrypted under the previous
GTK can be lost during rollover. Pairwise rekey requires a fresh join
and SNonce. The bounded `ManagedStation` coordinator applies the radio
channel and association context before delivering traffic. It records at
most eight outstanding submissions, reserves a control slot, opens WPA2
only on the exact acknowledged M4 ticket, and fences a radio whose
teardown could not be verified. Every pending transport completion has a
five-second deadline on the caller's monotonic clock. The event loop
must call expire while idle; receive, submit and completion also enforce
the deadline. A lost completion retires the station keys and pending
tickets and requires verified radio clear, rather than recycling an
uncertain descriptor or reporting a live link. Host fixtures verify
late-ACK rejection, fresh tickets after verified clear, and fencing when
clear fails. Fresh WPA2 scan selection never falls back
to a stronger Open AP of the same SSID. This is a shared userspace
transport boundary; no physical radio is wired to it yet. [Station](../../userspace/wifi-core/src/station.rs) ·
[WPA2](../../userspace/wifi-core/src/wpa2.rs) ·
[Interoperability fixtures](../../userspace/wifi-core/tests/station.rs)

## Physical targets

The kernel inventories PCI class `0280`. The Intel path reads `HW_REV`
and available `HW_RF_ID` from an assigned, memory-decoded BAR in D0.
It checks Intel TLV layout, firmware API and section bounds for uncompressed
`.ucode` files in `/system/firmware/intel/iwlwifi/` in the boot archive. Device authentication
of the image is part of firmware start. The log reports PCI and subsystem
IDs, selected or unresolved firmware and transport availability.
[PCI profiles](../../kernel/src/drivers/wifi/profiles.rs) ·
[Firmware layout](../../kernel/src/drivers/wifi/firmware.rs)

| Laptop | Controller | Firmware family |
| --- | --- | --- |
| ThinkPad X390, AC 9560 option | `8086:9df0`, Intel 9000 CNVi/JF | `9000-pu-b0-jf-b0-46` |
| ThinkPad X390, AX200 option | `8086:2723`, Intel AX200 | `cc-a0-77` |
| MSI Modern 15 A11M | `8086:a0f0 / 8086:0074`, Intel AX201 | Qu B0, Qu C0 or QuZ API 77, selected by CSR |
| MSI Modern 15 B12M | `8086:51f0 / 8086:0074`, Intel AX201 | `so-a0-hr-b0-89` on the observed So/HR2 profile |
| MSI Modern 15 B13M | `8086:51f1`, Intel CNVi | Radio and stepping to confirm for the test unit |
| MSI Modern 15 B5M and B7M | `14c3:0608`, MediaTek MT7921 | MT7961 WM firmware and MCU ROM patch |

The X390's two factory options require different Intel transport generations.
AX200 X390 plus AX201 MSI are the first common transport pair. The AC 9560
uses the 9000-generation boot path. MT7921 needs its own MCU protocol.
Record the exact controller and subsystem on the named laptops.
[Lenovo specifications](https://psref.lenovo.com/syspool/Sys/PDF/ThinkPad/ThinkPad_X390/ThinkPad_X390_Spec.PDF) ·
[MSI probes](../architecture/bare-metal-msi-modern-15.md#published-linux-inventories) ·
[OpenBSD iwm](https://man.openbsd.org/iwm) · [OpenBSD iwx](https://man.openbsd.org/iwx)

Physical link qualification requires an isolated AP, association, WPA2 key exchange,
IPv4 DHCP, bidirectional traffic and recovery after disconnect. Record the
image hash, firmware, PCI identity, AP security and guest log for each
model. WPA3-SAE, enterprise EAP, PMF, roaming, and HT/VHT/HE operation
require separate coverage. [Bare-metal roadmap](../../DUNIT_OS_BARE_METAL_ROADMAP.md)

## Intel Gen2 firmware probe

The boot option `wifi_gen2_probe=1` runs the diagnostic after timer setup.
It chooses the first AX200 CC or AX201 Qu/QuZ profile with a candidate
API 77 image in the sealed boot archive. AX201 selection checks the MAC
revision and HR2 radio ID. Start requires PCI D0, a mapped memory BAR and
disabled message interrupts. The B12M AX201 So profile uses Gen3 context
information and IML, which need their own startup path.
[Profile selection](../../kernel/src/drivers/wifi.rs) ·
[PCI claim](../../kernel/src/drivers/wifi/gen2_pci.rs)

The driver resets the device, builds a Gen2 v0 context and stages LMAC,
UMAC, paging and queue buffers below 4 GiB. It starts the firmware and
posts the first RX buffers after the RFH-ready interrupt. The diagnostic
checks the ALIVE v6 notification and its `0xcafe` status in the DMA buffer.
It extends the RFH pool for the command phase, submits `INIT_EXTENDED_CFG`
and `NVM_ACCESS_COMPLETE` on queue 0 and waits for `INIT_COMPLETE` before
requesting `NVM_GET_INFO`. It records the MAC from CSR strap or OTP, the NVM
version, antenna masks and the number of valid factory channel entries.
The factory profile is input for regulatory processing. The session sets
an absolute deadline for each firmware command and notification wait.
Stop verifies RFH idle, cessation of DMA master activity and reset before
clearing PCI bus mastering and checking Transactions Pending. Uncertain
teardown keeps DMA pages reserved.
[Boot probe](../../kernel/src/drivers/wifi/gen2.rs) ·
[Command sequence](../../kernel/src/drivers/wifi/gen2_init.rs) ·
[Linux context setup](https://github.com/torvalds/linux/blob/v6.15/drivers/net/wireless/intel/iwlwifi/pcie/ctxt-info.c) ·
[OpenBSD iwx](https://github.com/openbsd/src/blob/master/sys/dev/pci/if_iwx.c)

The host suite builds the 1792-byte context for the four official API 77
images and drives command replies and unsolicited notifications through
the RX DMA and interrupt model. The 8 December 2026 NVM diagnostic image, built with the
Minimal profile and a firmware overlay, booted in QEMU with BIOS and UEFI.
Both boots reported `[WIFI] Gen2 probe: no matching PCI adapter` and ran
`/app/dufetch` successfully. The image SHA-256 is
`80181446e00c6953e95777cb1029646751e37dfe0ee4733148e89a2b267ea40e`.
[Host tests](../../tools/test_wifi_firmware.py) ·
[Command and RX integration fixture](../../tools/test_wifi_gen2_init_host.rs)

For a hardware run, use a Minimal-profile image with uncompressed Intel
firmware in the boot overlay and enable the probe in the Limine command
line. Record the PCI identity, image hash and serial log. A completed boot
probe emits `[WIFI] Gen2 ALIVE api=77`, `[WIFI] Gen2 NVM version=...` and
`[WIFI] Gen2 stop: DMA retired`. Qu/QuZ selection requires a readable
`HW_RF_ID`. Blank RF IDs require a separate CRF identity path. Physical
ALIVE, NVM and teardown qualification remain open.

### Station command metadata witnesses

The explicit Gen2 diagnostic also reports immutable TLV 48 witness values
for PHY/MAC/binding and station contexts, time-event command/notification,
TX command/notification, both legacy/data-path scheduler queue commands and
RLC configuration.
These are only observed metadata: version 99 is unknown, version zero is
valid, duplicate entries are ambiguous and absence is explicit. Legacy
command lookup uses group 1; notifications retain their exact group, as in
[Linux fw/img.c](https://github.com/torvalds/linux/blob/v6.15/drivers/net/wireless/intel/iwlwifi/fw/img.c)
and [fw/file.h](https://github.com/torvalds/linux/blob/v6.15/drivers/net/wireless/intel/iwlwifi/fw/file.h).
No association, data TX/RX or new hardware operation is enabled by
these witnesses; the PHY/RLC layout-only serializer described below also
does not submit any command. Existing ALIVE and passive scan admission
criteria remain unchanged. The host fixture exercises missing, zero, 99,
exact command/notification groups and duplicate records across TLVs.

The PHY layout-only diagnostic accepts one unambiguous tuple: API 77 with
the existing passive-scan profile, unique PHY_CONTEXT version 4, unique
RLC_CONFIG version 2, UHB channel capability (bit 48) and no CDB (bit 40).
[Linux v6.15 PHY context](https://github.com/torvalds/linux/blob/v6.15/drivers/net/wireless/intel/iwlwifi/mvm/phy-ctxt.c)
and its [data-path definitions](https://github.com/torvalds/linux/blob/v6.15/drivers/net/wireless/intel/iwlwifi/fw/api/datapath.h)
identify the wide 32-byte PHY context with separate RLC v2; the independent
[OpenBSD iwx driver](https://github.com/openbsd/src/blob/master/sys/dev/pci/if_iwx.c)
also distinguishes the wide and legacy layouts. Do not select the legacy
shape or other versions by inference. The read-only serializer now constructs
a bounded 20 MHz PHY add/remove and separate RLC v2 body after a completed
passive survey, using a channel that is present in both NVM and MCC and
explicit bounded RX-chain counts. The diagnostic reports the body lengths and
wire command identities but never submits either command. Passive channel
admission does not authorize association or TX. Host fixtures compare exact
2.4/5 GHz golden bytes and reject unsupported profiles, versions and context
or antenna choices. All four exact API 77 firmware containers at
linux-firmware commit 397a1b97fc3659ced2f46c7db9ad36c7dbc5ce37
match this tuple; --gen2-phy-firmware-dir verifies their pinned hashes before
testing serialization against synthetic NVM/MCC. Actual physical station
operation remains unqualified.

### TX completion layout and station API admission

All four exact 77.864baa2e.0 firmware containers advertise TX command v9
with LONG_GROUP (1) reply version 7, and DATA_PATH SCD allocation command
v3/reply v2. The receive packet dispatch group is still legacy group 0;
the version table lookup is group 1 as in
[Linux v6.15 mvm/tx.c](https://github.com/torvalds/linux/blob/v6.15/drivers/net/wireless/intel/iwlwifi/mvm/tx.c).
Each image also sets capability 110 (MLD API) despite legacy MAC/BINDING
version rows. Native diagnostics report these immutable witnesses; they do
not infer that a legacy association ABI is valid or enable a TX queue.
The later [Intel maintainer fix](https://github.com/torvalds/linux/commit/93598167dcb6351ba40449d994244696168f1094)
documents the missing MAC_CONFIG v1 fallback in this firmware generation.

The host-only `gen2_mld_mac` builder admits only the four exact
length/SHA-256-pinned official images with the validated MLD and PHY evidence.
It serializes the 52-byte MAC_CONFIG v1 BSS add (unassociated), modify
(associated but controlled port pending), disassociate and ID-only remove
bodies. The AID, local MAC and explicit NIC acknowledgement capability are
bounded. The builder does not issue the command, authorize a controlled port,
configure a link/station or claim association. Exact official input tests
check golden bytes and reject even a same-length byte mutation.

The `gen2_tx_complete` module is currently compiled only by its host
fixture: one outstanding logical descriptor, exact terminal nonaggregated
48-byte response and matching scheduler sequence, no reuse in one bounded
256-slot qualification epoch. Wrong, stale, malformed or timed-out replies
never release uncertain ownership. It is not a native descriptor publisher,
DMA retirement proof, radio submission or working station path.

### Passive scan

The Limine boot option `wifi_gen2_scan=1` runs firmware initialization and
one passive 2.4/5 GHz scan. The driver checks the UMAC scan command versions
in the API 77 image. It uses the channels that appear as valid in both the
factory NVM and the current firmware regulatory profile returned by MCC.
The original 51-slot channel table is used for both responses, including
sparse slots; future 6 GHz slots are not admitted. The v15 channel band
field and separate OFDM probe-template segment describe 5 GHz without
enabling directed probes. The bounded scan-completion wait is 5 seconds
for 2.4 GHz only and 15 seconds for any 5 GHz channels.
It disables beacon filtering and sends a one-iteration UMAC request with
`FORCE_PASSIVE` and an empty directed SSID list.
[Radio setup](../../kernel/src/drivers/wifi/gen2_radio.rs) ·
[Regulatory response and scan request](../../kernel/src/drivers/wifi/gen2_scan.rs)

The shared unprotected Gen2 MPDU normalizer validates descriptor CRC/FIFO,
frame type/direction, lengths, header, fragmentation and optional FCS/padding.
It rejects protected or hardware-transformed frames, rather than stripping
a MIC or presenting them as plaintext. The scan path consumes this exact
normalizer. Complete raw CCMP receive mode and data TX remain separate
transport qualifications.

The driver waits for both the command reply and `SCAN_COMPLETE` with the
requested UID. It accepts beacons and probe responses with valid firmware
CRC and FIFO status from the requested channels. The report holds up to
32 BSSID and channel pairs and keeps the strongest observed RSSI for each.
Timeout, invalid DMA completions and thermal kill end the scan and enter
the existing stop and DMA retirement path.
Following successful teardown, the log shows `[WIFI] Gen2 passive scan complete`
with the regulatory profile and channel list, then a `[WIFI] Gen2 BSS` line
for each saved observation.
[Scan and completion](../../kernel/src/drivers/wifi/gen2_scan_run.rs) ·
[MPDU decoder](../../kernel/src/drivers/wifi/gen2_mpdu.rs)

On 9 December 2026, 75 Gen2 and firmware host checks passed with the
installed firmware check enabled. The DMA fixture verified both orders of
the command reply and scan completion, an empty result, channel and CRC
filtering, and thermal stop. The diagnostic Minimal-profile ISO booted
under SeaBIOS and OVMF and reported `[WIFI] Gen2 passive scan: no matching PCI adapter`.
Its SHA-256 is `e230d04648352df9a3e272adce94d8ae12e4e1f3b6740fa7c9bf7bc758c34f8a`.
Physical scan qualification and managed RX/TX through `netd` remain open.
[DMA integration fixture](../../tools/test_wifi_gen2_init_host.rs)

### DMA ring reuse

The driver posts eight RX buffers for ALIVE and extends the pool to 504
for firmware commands and scanning. It returns fully read buffers to the
RFH in batches of eight. The free and completion indices wrap independently.
Each repost changes the buffer's descriptor ID to reject a stale completion
already in the ring. A partially read buffer stays CPU-owned, including
when one DMA buffer contains several notifications. The phase deadline
also applies while the RX ring is busy.
[RFH ring](../../kernel/src/drivers/wifi/gen2_alive.rs) ·
[Firmware session](../../kernel/src/drivers/wifi/gen2_init.rs)

The command/notification worker has a separate bounded notification wait
after an acknowledged command. It owns the phase deadline exclusively:
a second wait or command cannot reset it. A single worker step never
sleeps and reports expiry separately from command timeout. The passive
survey fences an unresolved or malformed scan completion until device
stop, rather than reusing the firmware scan UID. Host DMA fixtures verify
both completion orderings, the deadline and the no-republication fence.

The command TX queue uses a common TFH descriptor encoder for up to 25
DMA segments. The encoder validates lengths and rejects segments ending
on or crossing a 4 GiB boundary. A matching firmware reply releases the
command buffer and lets the driver reuse the descriptor window.
[TFH encoder](../../kernel/src/drivers/wifi/gen2_tfh.rs) ·
[Command ring](../../kernel/src/drivers/wifi/gen2_command.rs)

The 9 December 2026 follow-up passed 84 Gen2 and firmware host checks,
including 1,041 command and reply exchanges in one session and deadline
enforcement with queued notifications. Both QEMU firmware modes booted the
updated diagnostic image and reached the terminal after reporting no
matching adapter. The image SHA-256 is
`ff3eb9bb24415049d065c6e45d2d55f338435faf55de9cbcfbc869a7e7246096`.
Physical RFH reuse requires qualification. The data TX queue and managed
radio interface remain open.
[DMA integration fixture](../../tools/test_wifi_gen2_init_host.rs)

## nmcli commands

DWM and Full ship the native `/app/nmcli`. A client with the existing
`SCOPE_STATUS` grant can run `nmcli general status`, `nmcli device status`
and `nmcli device show [nicN]` through the live `netd` status protocol.
For a human-readable snapshot and first-boot limitations, see
[Terminal network diagnostics](terminal-diagnostics.md).
`nmcli device wifi list`, `rescan` and `connect` return exit 8 until the
radio control path is available. Upstream `nmcli` uses GLib/GIO, libnm and
NetworkManager's D-Bus API. Porting the daemon also needs a Dunit adapter for
the Linux rtnetlink/nl80211 and supplicant interfaces.
[Native command](../../userspace/system_apps/nmcli/src/main.rs) ·
[NetworkManager D-Bus API](https://networkmanager.dev/docs/api/latest/spec.html)

## Host checks

```sh
cargo test --manifest-path userspace/wifi-core/Cargo.toml --locked
cargo test --manifest-path userspace/system_apps/nmcli/Cargo.toml --lib --locked
python3 tools/test_wifi_firmware.py
```

The WPA2 and CCMP fixtures compare on-wire bytes against independent
OpenSSL/Python vectors. The firmware runner accepts `--firmware-dir` to
exercise the official Intel blobs from a lab Linux installation.

The 8 December 2026 DWM run booted under OVMF with a VirtIO Ethernet peer.
A sealed boot-catalog fixture granted `nmcli` status access. The command
retried while `netd` registered its socket bridge, printed the observed
`connecting` state during address probing and exited with code 0.

## PCI inventory beyond Intel

Inventory recognizes exact PCI candidates from the [Linux v6.15 wireless
PCI tables](https://github.com/torvalds/linux/tree/v6.15/drivers/net/wireless):
Realtek rtlwifi/rtw88/rtw89 (RTL8723BE, RTL8821CE, RTL8822BE/CE,
RTL8852AE/BE/CE), Atheros ath9k (AR9300, AR9485, AR9580, AR9462),
ath10k (QCA988X, QCA6164, QCA6174 and the QCA9377 candidate),
Qualcomm ath11k/ath12k (QCA6390, WCN6855, QCN9074, WCN7850,
QCN9274) and mt76 MT7920/21/22/25. The 168c:0042 identifier is
ambiguous in ath10k hardware-version definitions; the label is not a
verified chip revision. All these entries remain transport=unavailable, with no CSR access,
selected runtime or radio operation. MT7921 and RTL8852BE additionally
report bounded candidate firmware containers as described below. The separate
[Qualcomm PCI firmware diagnostic](wifi-qualcomm-diagnostic.md) inventories
ath10k/11k/12k candidate files without hardware or board selection. The host
fixture tests their precise vendor/device aliases, unknown IDs, and
non-Intel refusal by the Gen2 transport; it also asserts unchanged Intel
firmware matches and no register reads for the new families.

### RTL8852BE candidate MFW catalogue

The Realtek PCI aliases 10ec:b852 and 10ec:b85b use an independent
read-only catalogue inspector for /system/firmware/realtek/rtw89/rtw8852b_fw-1.bin.
The layout and CE preference follow Linux v6.15
[rtw89/fw.h](https://github.com/torvalds/linux/blob/v6.15/drivers/net/wireless/realtek/rtw89/fw.h)
and [rtw89/fw.c](https://github.com/torvalds/linux/blob/v6.15/drivers/net/wireless/realtek/rtw89/fw.c).
All extents, table ranges, overlaps and ambiguous selectable entries are
checked. The catalogue reports non-manufacturing CE/normal counts and
possible cut values only; actual silicon cut remains unknown and the
runtime selection is explicitly unresolved. No PCI revision substitution,
register access, inner-image download or connectivity is enabled.

The official linux-firmware 20250613 blob (1,244,784 bytes) contains
CE images for cuts 1 and 2, two WoW images and a log-format record; it
contains no normal-type-1 image. The exact standalone host test checks
the pinned SHA-256 before inspecting this complete catalogue:
python3 tools/test_wifi_rtw89_firmware.py --firmware-file /path/to/rtw8852b_fw-1.bin.
Synthetic fixtures cover malformed/overlapping/duplicate entries, unknown
cuts, CE preference, normal fallback and manufacturing exclusion.

The combined firmware host runner on 2 January 2027 passed 130 default
tests, plus the exact MT7921 pair and four Intel PHY/RLC image witnesses.
The independent pinned MFW test also passed. A private Minimal build with
all seven exact firmware blobs reached the terminal under both SeaBIOS and
OVMF (two TCG vCPUs), reported no matching Gen2 adapter, ran dufetch and
retired its VFS handles. None of these tests asserts a physical association,
RF transmission, packet delivery or DHCP.

### MT7921 candidate firmware containers

The MT7921 PCI IDs 14c3:0608 and 14c3:7961 have a separate, read-only
container inspector; no Intel CSR/TLV logic is reused. It checks the ROM
patch and WM image named by [Linux v6.15 mt792x.h](https://github.com/torvalds/linux/blob/v6.15/drivers/net/wireless/mediatek/mt76/mt792x.h)
under /system/firmware/mediatek/. Bounds follow the independent
[patch and WM container layouts](https://github.com/torvalds/linux/blob/v6.15/drivers/net/wireless/mediatek/mt76/mt76_connac_mcu.h)
and the [download-region interpretation](https://github.com/torvalds/linux/blob/v6.15/drivers/net/wireless/mediatek/mt76/mt76_connac_mcu.c).
It reports missing, duplicate, malformed or bounded candidate files, with
bounded region counts and lengths. In the exact linux-firmware tag 20250613
(commit 12fe085fa4096dedd82a9af0901fb8721379011f), the WM has four
downloadable regions, one non-download region and 152 unparsed bytes before
its region table. The inspector reports those bytes and never interprets
them as download data. The optional host runner argument
`--mt7921-firmware-dir` checks both exact SHA-256 fingerprints before testing the pair, separately
from Intel ucode.
It does not authenticate a firmware image,
match silicon/stepping, issue MCU commands, enable DMA, or claim Wi-Fi
connectivity.

The shared validated region visitor and read-only PCIe transfer plan now
enumerate exactly the downloadable bytes, excluding declared padding,
non-download records and opaque tail. The official pair yields 23 patch
and 173 WM chunks (up to 4096 bytes each); the diagnostic reports the
plan count and does not submit anything. The host-only admission/response
fixture checks a serialized init command, solicited-response correlation and
all 196 exact source slices with retry after backpressure. Queue admission
is not hardware completion; device ownership, DMA rings, response demux,
patch semaphore, READY and radio operation still require implementation.

The follow-up on 2 January 2027 passed 143 default host tests and 7
separately enabled exact-firmware tests (MT7921, RTL8852BE, Intel PHY,
TX and MLD). The native x86_64 kernel compiled and a private Minimal
firmware-overlay image booted under SeaBIOS and OVMF (two TCG vCPUs),
reported no matching Gen2 adapter, ran dufetch and retired its VFS
handles. These results qualify bounded host logic and the no-radio
regression only; no physical Wi-Fi link was tested or asserted. The host fixtures exercise malformed/truncated layouts and a
PCI inventory path without non-Intel register access.

On 2 January 2027 the full firmware host runner passed 104 default tests
and the exact MT7921 pair test. A source-built private Minimal kernel and
firmware overlay booted in SeaBIOS and OVMF (TCG, two virtual CPUs) and
ran dufetch with clean VFS handles. Neither VM contained a Wi-Fi adapter;
these runs verify absence-path boot regression, not MCU initialization or RF.

## Common backend direction

The station protocol and its bounded transport contract are shared across
chip families. Intel Gen2 is the current implementation lane; Intel other
generations and Realtek, MediaTek, Qualcomm/Atheros, and additional families
require chipset-specific firmware, DMA/control and data paths. A family
name alone is not device compatibility. Driver claims require exact PCI
identity and actual qualified hardware/firmware. Unsupported adapters must
remain explicit failures rather than reporting a connected link.

The first managed-station and Gen2 normalization revision passed 13
userspace host tests and 86 firmware/Gen2 host checks (one external-firmware
check not run without the exact official blob). Source-built kernel BIOS
and UEFI QEMU boots reported no matching PCI adapter and completed dufetch.
These are protocol/descriptor/absence checks, not physical connectivity.

### MT7921 / MT7922 read-only readiness candidate

The exact MediaTek/ITTIM PCI family now selects its own WM and ROM patch
paths; MT7920/MT7925 remain outside this transport. Firmware containers and
pinned SHA-256 are reported independently, with `submitted=false`. MT7922
uses a distinct encrypted linux-firmware 20250613 pair; never substitute
an MT7961 image based only on the marketing family. Actual ASIC ID must
match after verified ownership.

The default-off `private-mt7921-native-adapter` compiles the bounded native
Dunit-owned BAR0/WFDMA transport, including the distinct post-start MCU RX4
ring and exact solicited read-only `GET_NIC_CAPAB` after fresh device READY.
Its permanent MAC/PHY/6 GHz capability is observation, never country,
channel, power or scan authorization. No RF, data/association or network
queue registration is enabled. The adapter has no boot or public caller;
it still requires a genuine exclusive verified BAR0 resource, prior stop,
transaction drain and direct coherent DMA-domain provider. Existing PCI
assigned BAR base or disabled bus mastering alone cannot manufacture this
proof. No physical Wi-Fi readiness is claimed by host tests or no-chip
QEMU boot. The corresponding kernel feature remains compile-only.
