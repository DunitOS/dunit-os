# Physical desktop and wired network checks

Run these checks on a named configuration after a successful BM1 boot. Keep
one [attempt record](bare-metal-reference.md#attempt-record-template) per input
device or network configuration. Record the edition, image hash, firmware
mode, peripherals and full serial capture.

## BM4 desktop and input

Use the release DWM image with its default desktop configuration. Record the
display connector, actual mode and backend. The serial line
`[DISPLAY] backend: limine (fixed)` identifies the fixed framebuffer path. Record
the observed mode even when it differs from the mode requested in Limine.

1. Open Terminal from the dock. With the physical keyboard, type
   `echo BM4-KEYBOARD-OK` and press Enter. Check that the exact text appears as
   command output and the prompt returns. Type `aB-19` into a fresh prompt,
   using Shift for `B`, then erase it with Backspace. Check press and release
   by typing a lowercase letter immediately after a shifted one. For the
   PS/2 repeat row, hold a key briefly and check that repetition stops on
   release. The USB boot path reports individual key transitions.
2. Open Files and Calculator from the dock. Use Alt+Tab to switch between
   windows and check that the selected window receives input. In Files, open
   and return from a directory and scroll in a listing longer than the window.
   Check that the listing moves and repaint leaves the rows readable.
3. In Calculator, click `1`, `2`, `+`, `3`, `=` and check that the display shows
   `15`. Drag the window by its title bar, then resize it from an edge and a
   corner. Check the result is still visible after repaint. Close it with
   Super+Q and reopen it from the dock. Return to Terminal and run the echo
   command again.
4. Record pointer travel to each screen edge, each available button and the
   wheel. For an xHCI pointer, run the scene with the chosen device connected
   directly at boot. Use one pointing device at a time when identifying the
   input path. For an xHCI boot keyboard, connect it before power-on and
   record `[USB:xHCI] HID keyboard bound port=` along with visible output.
   Repeat the input checks with the xHCI keyboard and pointer together if
   that is the proposed reference setup.

For systems whose checked FADT (revision 3 or newer) explicitly reports no
8042 controller, connect a directly supported USB keyboard and pointer before
boot. Record `[I8042] firmware reports absent; legacy I/O skipped` and
`[IRQ] IRQ0 PIT enabled; IRQ1 and IRQ12 masked (firmware)` from the ordinary
release boot, then complete the scene using those devices. This records the
firmware-selected route, not a physical input pass by itself. A separate
legacy system must still exercise its real PS/2 keyboard and pointer. An
unavailable, invalid, or older FADT retains the existing legacy route.
See [ACPI IA-PC boot architecture flags](https://uefi.org/specs/ACPI/6.5/05_ACPI_Software_Programming_Model.html#ia-pc-boot-architecture-flags).

For one composite device, connect it directly before power-on and use its
keyboard as the only USB keyboard. Look for the keyboard and mouse or tablet
binding records with the same `port` and `slot` and distinct `dci` values. Then
perform the typing and pointer steps using that device.

Keep a photograph or video of Terminal output, the Calculator result and the
window after resizing. Record resize and wheel results for each device, along
with visual corruption or stuck input. The existing QEMU scene is a reference
for DWM behavior and assertions. [Desktop manual](desktop.md) ·
[Window actions](../../tools/test_dwm_window_actions.py) · [USB driver](../../kernel/src/drivers/usb/mod.rs)

### Firmware input gate: emulated regression (2027-01-01)

The x86_64 release kernel passed two isolated Minimal BIOS QEMU TCG boots
(q35, 2 CPUs, 512 MiB) with the same ISO:

- Ordinary i8042 present: legacy interrupt route retained; `exec /app/dufetch`
  completed with exit 0 and clean VFS handles.
- `i8042=off`, direct xHCI USB boot keyboard: the firmware absence and IRQ
  masking markers were observed. Calculator sessions returned 222, 143 and
  371 via typed input, including Shift, Backspace and command recall, with
  exit 0 and clean VFS handles in both sessions.

All required markers and no forbidden markers were observed. This was a
BIOS-only emulated regression, not UEFI or named physical PC qualification.

### Sparse higher-numbered xHCI root ports (2027-01-01)

The controller register extent already bounds the full firmware-reported
root-port range. A host test reproduced the old discovery cutoff: a single
powered device on logical port 40 was counted as zero. The corrected code
finds powered connected higher ports, never powers ports above 32, and
retains at most 32 active connected-device probe attempts and the existing
DMA page/endpoint limits. Invalid all-ones status is not a connected device.
30 host USB tests passed. A native release kernel and standard hybrid Minimal
ISO were built; the official image validator passed. The same ISO passed
both ordinary BIOS QEMU with PS/2 and BIOS QEMU with i8042 disabled and
an ordinary direct xHCI boot keyboard, including typed Calculator and recall.
The high-port fixture used host RAM, not an actual high-numbered physical
port. Named physical hardware and UEFI machine execution remain unqualified.

### I2C HID touchpad on ThinkPad X390

Boot the X390 in UEFI mode with the Minimal and DWM live images. If using
Ventoy, select the drive from the F12 boot menu and record the ISO mode used.
Keep an attempt record for each edition and pointer configuration.
[Attempt record](bare-metal-reference.md#attempt-record-template)

1. Boot Minimal with the USB mouse unplugged. Run `touchpad` and record the
   controller PCI address and ID, ACPI device and resource source, HID register,
   VID:PID and report counters. Save `[I2C-HID] initialized` and `[I2C-HID] active=`
   from the boot capture. Run `touchpad poll` and swipe during the three-second
   sample. Record the packet and error deltas. Compare the `pos` values from
   opposite swipes and check that the coordinates follow the direction of motion.
2. In separate `touchpad poll` samples, hold the primary click through the end
   of one sample and release it for the next. Check `btn=1` while held and `btn=0`
   after release. For a parallel Precision Touchpad (PTP) clickpad, repeat with
   a two-finger press and check `btn=2` while held. Run `help` until output
   extends past the visible viewport, then use two fingers at the shell prompt
   to scroll back through the output and return to the prompt.
3. Boot DWM with the USB mouse unplugged. Open Terminal and run `touchpad`.
   Record the report mode and counters. Move the pointer to all four edges,
   click in Calculator and drag a window, then verify the window stops moving
   when the button is released. In Files, use a secondary click inside the
   listing to open its context menu. Dismiss the menu, focus the Files window
   and scroll a long listing in both directions with two fingers.
4. Repeat each edition with the USB mouse connected directly before boot.
   Record `[USB:xHCI] HID mouse bound port=` and the USB identifiers. Use the
   touchpad, then the USB mouse, then the touchpad again. Check motion, button
   release and scrolling at each switch. Compare `usb` and `touchpad` counter
   snapshots in Minimal around each device's input. Record the visible response
   in DWM.

The X390 procedure exercises Intel Cannon Point-LP Serial IO DesignWare.
The polled driver reads the touchpad's
static I²C `_CRS` resource and resolves its HID descriptor register through
simple `_DSM` dispatch in DSDT/SSDT. The driver resolves the controller's
absolute ACPI path and binds through its `_ADR` on PCI segment 0, bus 0. The
driver requires a RESET completion report and uses the device's default input
mode. PTP gestures
require a complete parallel contact frame in one report. Mouse compatibility
mode provides motion, buttons and wheel events as declared in its descriptor.
Input-mode switching, split contact frames and other controller families
require separate coverage.
[ACPI discovery](../../kernel/src/drivers/i2c/acpi_hid.rs) ·
[DesignWare controller](../../kernel/src/drivers/i2c/designware.rs) ·
[PTP decoder](../../kernel/src/drivers/i2c/hid_desc.rs) ·
[Modern 15 controller profiles](bare-metal-msi-modern-15.md)

On 8 December 2026, both release profiles reached their terminals under QEMU
q35 with OVMF. With no matching I²C controller, both reported
`[I2C-HID] active=0`. `touchpad poll` displayed the inactive status and the
terminal accepted a follow-up command. Host tests cover ACPI binding, HID
report decoding and simulated DesignWare transactions. The X390 input test
remains open. [Host tests](../../tools/test_i2c_hid_host.py)

### Intel HDA playback

Boot the Minimal image in the machine's UEFI boot mode. On a ThinkPad X390,
connect the Ventoy USB drive and use F12 to select it. At the prompt, run
`audio` for the PCI controller count and `audio test` for a half-second tone.
Repeat once with wired headphones connected if the machine has a headset jack.
Record what was audible for each output. The `[HDA] PCM completed` line records
the PCI controller, codec ID, pin and DAC. It establishes DMA progress. Record
speaker or headphone output separately.

On 6 December 2026, the ThinkPad X390 operator reported a usable Minimal
session and audible playback after selecting
`DunitOS-Minimal-X390-initrd-v2.iso` in Ventoy's default mode. The image
SHA-256 was `6d90589831b96ba4610796a258851e86dd16dadf209d06a521a0d2cd46843da2`.
Linux identified the analog codec as Realtek ALC257 (`10ec:0257`, subsystem
`17aa:22ac`) and separately listed Intel Kabylake HDMI (`8086:280b`).
The operator report did not identify the physical output connector or include
a serial capture. DWM and the renamed live archive passed the Ventoy UEFI
tests in QEMU and are separate physical acceptance rows.

The same diagnostic is available to a system-control shell in DWM Terminal.
`audio play /absolute/file.pcm` plays up to two seconds of raw 48 kHz stereo
signed 16-bit little-endian PCM. Start with the test tone when qualifying
an unfamiliar codec.
To qualify streaming on the X390, select the DWM image in Ventoy's default
mode, open Terminal from the dock and run `play /assets/audio/demo.ogg`.
Record whether the full melody is audible and whether the prompt returns.
Repeat with headphones to qualify that output separately. The DWM streaming
test in QEMU verifies the PCM captured from the emulated HDA controller.
[Music playback](audio.md)

On 6 December 2026, `DunitOS-DWM-X390-Music.iso` loaded its live archive in
Ventoy's default mode under QEMU/OVMF, reached the stock DWM desktop and
played the 7.52-second demo through emulated Intel HDA. The copied image
SHA-256 was `638216d0b50376478a08a784b4aa3fceab944f5face7e98d91453141b5029569`.

On 6 December 2026, the X390 operator reached DWM from
`DunitOS-DWM-X390-Born-2-Lose-Test.iso` and heard approximately one to three
seconds of MP3 playback before `play: PCM write: I/O error`. The image hash
was `0ac37ec9f83eb578c1c60cfe01c51e7f5fa5e21e79521993d8021c47f80839b9`.
The photo records the visible failure. The follow-up
`DunitOS-DWM-X390-Born-2-Lose-HDA-Fix.iso` completed the full 183.205-second
track in both channels after a Ventoy UEFI boot in QEMU. Its SHA-256 was
`4ef7f67762ccbbaa6b482440ce07cec810c303655c43756d25405fd11bf5caad`.
The same day, the operator reported uninterrupted MP3 playback with that
image on the physical ThinkPad X390. The physical output connector and a
serial capture were unavailable for this run.

For emulation, run `python3 tools/test_audio_playback.py --uefi`. The test
uses the shared QEMU harness and checks two 440 Hz stereo signals from the WAV
backend. A second run with `--reuse-image --controller intel-hda --codec hda-micro`
exercises SeaBIOS and a speaker pin. [Driver](../../kernel/src/drivers/audio/mod.rs)

## BM5 wired interface and application I/O

Start with the Intel `8086:100e` adapter on an isolated Ethernet link. Check
the adapter maps to the `net_device` index recorded in the boot catalog. Index
`0` is the first usable Ethernet port in PCI scan order. Dunit polls physical
adapters and uses PIC IRQ 10 or 11 on the qualified QEMU 8254x routes. Collect
bidirectional frame progress along with the reported queue mode. On the MSI
A520M-A PRO repeat the cold boot and service restart checks with the integrated
Realtek `10ec:8168` XID `541`.
[NIC discovery](../../kernel/src/drivers/net.rs) · [Packet admission](../../kernel/src/drivers/net/packet.rs) ·
[Stock boot catalog](../../services/boot/netd.toml) ·
[Controller matrix](../network/native-packet-queue.md#ethernet-controllers)

| Row | Guest and peer | Evidence for a pass |
| --- | --- | --- |
| Release DHCP and link | Boot stock DWM with a local DHCP peer on the isolated link. Record the lease and peer address. Probe the leased address from that peer. | The catalog delivers the `netd` grant. The guest logs `[NETD] DHCP bound` for the expected address. The peer sees matching DHCP and ARP, plus ICMP echo reply. Disconnect and reconnect the cable and record resumed traffic and any lease change. |
| DNS and TCP application traffic | Use a separate diagnostic image with a boot-catalog client granted its declared socket scope. Pin the DNS answer, endpoint and payload on the isolated peer. | Guest results match the expected name, address, byte count and payload hash. Peer records confirm both directions. Save the client grant and peer capture with the attempt. |
| Supervised restart | In the diagnostic image, trigger the fixture's controlled service failure with an active client and record the peer connection. | The old socket reports the defined closure error. The supervisor restarts `netd` and a new connection exchanges verified data. Record DMA retirement after confirmed stop or quarantine if the stop is unconfirmed. |
| IPv6 and HTTPS | Qualify each extension with the matching diagnostic client, local peer and configuration. Install the test trust root in the diagnostic image and record valid boot UTC for HTTPS. | Verify expected IPv6 addresses, routes and bidirectional data. For HTTPS, verify the hostname and response hash and record a deliberately invalid certificate rejection. |

The DWM image ships `netd` and its sealed service entry. The `dnet` utility,
diagnostic clients and browser-network service require test composition and
their configured authority. The stock DWM row ends at the observed driver and
service behavior. [DWM image composition](../../images/dwm/profile.json)

Use the socket, DNS, acceptance, IPv6 and HTTPS contracts as assertion
references. Their Python peers use the QEMU harness transport. For a physical
row, document the equivalent Ethernet peer and endpoint values. The existing
acceptance client expects fixed lab addresses, names and payloads, so record any
fixture adaptations and build identity. Keep restart injection and custom trust
roots in the diagnostic image. [Socket contract](../../tools/net_socket_markers.json) ·
[DNS contract](../../tools/net_dns_markers.json) · [Restart harness and overlay](../../tools/net_acceptance_markers.json) ·
[IPv6 contract](../../tools/net_ipv6_markers.json) · [HTTPS contract](../../tools/net_https_markers.json)
