# Modern-only VirtIO PCI keyboard — 2026-12-26

Scope: private x86-64 QEMU q35, SeaBIOS/OVMF, TCG, 512 MiB, four vCPUs.
The private DUNITRD1 contains one real marker file; this is a native kernel
terminal fixture, not a release or desktop image. No ARM DMA transport,
physical keyboard, installed-system, GUI seat behavior, mouse/tablet, LEDs,
hotplug, or arbitrary userspace input permission is claimed.

## Existing gap and implementation

Before this change no VirtIO input driver existed. In the first genuine
pre-keyboard native BIOS run, QEMU had i8042 disabled, PCI 00:05.0 actual
ID `10521af4`, and traced real key events, yet no terminal command appeared.
Those initial raw logs were lost during a cloud reset. The initial prototype
also correctly refused the 256-entry preliminary queue budget; an actual
quiesced QEMU PCI_CFG readback then reported both queue sizes `0x0400`.
The final implementation accepts up to 1024 entries per queue and exactly
bounds private DMA to a maximum of 18 pages (8 + 8 rings, 2 event buffers).

The device-local modern PCI_CFG owner negotiates only VERSION_1. It checks
a complete device-config extent, sets both EV_BITS selectors, and compares
bounded keyboard capability bitmap/size/generation before DMA allocation.
A same-ID mouse or tablet is not classified as a keyboard merely by the PCI
ID. No IRQ/MSI feature, arbitrary app DMA, new device node/rights, or new
seat ABI is introduced. One polled keyboard is attached, the existing
interrupt-deferred service drains its event queue. A status queue is safely
initialized but left empty: the existing seat has no LED-output contract.

The two ring regions and fixed 8-byte private buffers are initialized before
any physical address reaches hardware, then retained before publication.
Completion batches validate used-index progress, each exact length, range,
and duplicate head before any consumed descriptor is reposted. A compact
2KiB head list, 128-byte seen bitmap and 8-byte event scratch avoid an 8KiB
RX event array on the stack. Supported EV_KEY records convert to the existing
Set-1 queue; incomplete frames wait for SYN_REPORT, unrelated events and
unsupported keys are ignored, and dropped/invalid/oversized frames retire
the source. Press/release/repeat, extended keys and modifier snapshots use the
existing queue; independent VirtIO modifier ownership prevents a reset from
clearing PS/2 or USB holds. On ownership loss, confirmed reset/disabled
queues/zero pointer readback/BME-off are required before DMA is released;
otherwise the regions remain quarantined. Every held key of this source is
released and no pending uncommitted input is fabricated. This is a fixed
single keyboard owner, no hotplug, reconnect or physical HIDs claimed.

## Native results

QEMU 10.0.13; actual x86 production ELF built warning-free, SHA-256
`1726e5e7eedfb7c2567911e3da193970f89ea03d6144487bbdb1cf88bb91c991`;
private ISO SHA-256
`ff0acfe35c0261fad93237e6bd8a7f4f6992823170925af0f1bed9d411bde63f`;
private one-file archive SHA-256
`60bf35b5b0ac2202e5e029bbff8b37ebbfa990023af226db3ee31dccb9a65f8b`.
All lanes explicitly disable i8042. No USB input device is attached.

| Native lane | Verified actual outcome |
|---|---|
| Modern keyboard BIOS | Terminal prints standalone `MiXeD+42` exactly twice, `lower_case` once; genuine Shift, Backspace, Up-history, Enter; 80 QEMU key event trace lines |
| Modern keyboard UEFI | Same exact commands and trace count; both live rings verified |
| Modern keyboard BIOS, BME-loss with held Shift | Same real input first; real PCI command `0507` → `0503`; owner detects lost PCI ownership, reports `DMA retired; released_keys=1`; later traced input does not execute |
| Modern-only VirtIO mouse BIOS | Same PCI device ID, real capability bitmap rejected, `not keyboard; no DMA published`; zero pointers and reset state |

Each BIOS/UEFI positive lane had 65 exact external QMP reply checks, including
known common capability and PCI_CFG header, every selector write, status 15,
both queue sizes 1024 and enable 1, plus all 12 physical-address words. The
BIOS live command was `0507`, descriptor/driver/device queue addresses
`67000/6b000/6c000` and `6f000/73000/74000`; UEFI command `0407`, addresses
`14000/18000/19000` and `1c000/20000/21000`. All pointers are checked aligned,
nonzero and exact ring layout distances +16384 and +20480. The fault lane
had 133 exact QMP reply checks, including live, explicit BME-loss injection,
and retired command `0103`, status/enable zero, all 12 pointer words zero.
Its 134 traced key events include post-loss user input; no post-loss command
executed. The actual mouse rejection had 65 exact QMP checks: command `0103`,
status zero, both queues disabled and all 12 pointer words zero. No native
lane reported VirtIO input queue-full, panic, user fault, or quarantine.

## Host evidence and reproduction

The production driver host suite (26 tests) and existing USB/common FIFO
suite (17 tests) passed `-D warnings`. The former exercises a register/ring
oracle independent of the production layout, exact native-sized 1024 entries
with 18-page allocation/full batch, malformed size/index/duplicate/length,
partial frames, no fake repeat/output, actual source release isolation,
uncertain reset quarantine, partial queue publication and unpublished OOM.
The USB/common FIFO test also checks all three source modifier masks and
preserves PS/2 prefix atomicity across VirtIO events.

Build the repository production x86 kernel and a validated private terminal
ISO. `tools/prepare_modern_keyboard_markers.py --mode bios|uefi|fault|mouse
--output <new marker JSON>` generates exact virtual-model QMP checks for
QEMU 10.0.13. Pass the file to `tools/qemu_test.py` with
`--qemu-arg=-machine --qemu-arg=i8042=off --qemu-arg=-device
--qemu-arg=virtio-keyboard-pci,disable-legacy=on,disable-modern=off,addr=05.0`,
use `--uefi` for OVMF, or choose `virtio-mouse-pci` for the negative lane.
Use a trace event file containing `input_event_key_qcode`, `input_event_sync`,
and `virtio_input_queue_full`, passed using `--qemu-arg=-trace` and
`--qemu-arg=events=<file>`. These tests operate only on a fresh explicitly
identified disposable virtual PCI function, not physical hardware.
