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

For one composite device, connect it directly before power-on and use its
keyboard as the only USB keyboard. Look for the keyboard and mouse or tablet
binding records with the same `port` and `slot` and distinct `dci` values. Then
perform the typing and pointer steps using that device.

Keep a photograph or video of Terminal output, the Calculator result and the
window after resizing. Record resize and wheel results for each device, along
with visual corruption or stuck input. The existing QEMU scene is a reference
for DWM behavior and assertions. [Desktop manual](desktop.md) ·
[Window actions](../../tools/test_dwm_window_actions.py) · [USB driver](../../kernel/src/drivers/usb/mod.rs)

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
the adapter maps to the `net_device` index recorded in the boot catalog. The
stock grant is for index `0`. Dunit requires legacy PIC IRQ 10 or 11 for this
packet path. Linux PCI discovery and IRQ assignments help select a candidate.
Collect bidirectional frame progress to qualify the Dunit driver on that route.
[NIC discovery](../../kernel/src/drivers/net.rs) · [Packet admission](../../kernel/src/drivers/net/packet.rs) ·
[Stock boot catalog](../../services/boot/netd.toml)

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
