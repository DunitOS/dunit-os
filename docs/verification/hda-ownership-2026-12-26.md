# Intel HDA DMA ownership, 2026-12-26

Scope: existing exclusive x86 HDA PCM controller, both bounded kernel playback
and `/dev/audio`. No new ABI, rights, audio mixing policy, device exposure or
physical hardware support claim. QEMU TCG 10.0.13, not physical hardware.

## Native defect reproduction

The old controller performed destructive BAR sizing before verified reset or
bus-master disable. Its local DMA allocation freed backing after stream/ring
stop, but `Drop` restored the original PCI command (including inherited BME)
without a confirmed full reset or clearing DMA base registers. The actual
emulated controller could retain freed ring addresses with mastering enabled.

Private x86 terminal ISO SHA256
`4adf5842e6498a62b3e2bae51792aeec1e33c1882dd169e4b717dfc34ccf5ebb`,
q35 BIOS, 512 MiB/4 vCPU, ICH9 HDA 8086:293e at 00:05.0 with hda-output.
The external QEMU monitor paused the VM, verified ID `0x293e8086`, assigned
BAR0 `0xfebf0000`, GCAP `0x4401`, zero initial command/response/position
addresses, and PCI command `0x0103`. It changed only BME to `0x0107` while the
emulated idle controller was paused, checked readback, and resumed. After
actual `audio test` returned success (24000 frames), it independently observed
PCI command **0x0107**, GCTL=`1`, CORB=`0x00067000`, RIRB=`0x00067400`,
output BDL=`0x00067c00`. These were nonzero stale DMA bases after the old
owner's normal return and release. This is native register evidence of the
unsafe ownership handoff, not a claim that a real physical DMA write occurred.

The preceding unchanged normal-control lane also played two actual diagnostic
tones into QEMU WAV, 440.00 Hz/0.498 s and 439.50 Hz/0.455 s, both channels,
peak4096, using the existing independent PCM oracle.

## Repair

- Reject active MSI/MSI-X ownership before any controller mutation. Read the
  assigned mandatory first register page without touching PCI BAR masks,
  verify sanitized PCI command/BME-off before MMIO, then verify actual global
  reset and stopped engines, controller identity (GCAP), and cleared DMA bases.
  Only then use the existing checked quiesced BAR probe. The physical register
  extent must cover the header; a failed/relocated/unconfirmed BAR is offline.
- Replace HDA's private unconditional DMA free with the existing shared
  `DmaRegion` ownership contract. Command/response and PCM backing is marked
  published before their addresses or descriptors are visible. Ring sizes,
  control/pointer registers, stream BDL/length/format and position-base writes
  have checked readbacks. Bus mastering is enabled only with verified PCI
  command readback. A bad response index cannot be consumed.
- Global retirement is bounded and fail-closed. Stop all GCAP-described stream
  engines and command/response/position DMA, assert global reset, independently
  disable BME with PCI readback, verify unchanged GCAP and stopped engines,
  clear and verify both halves of all DMA base registers plus stream length and
  last valid index. Restore the original PCI command with **BME stripped**.
  Only after all gates may the private DMA regions retire and free pages. On
  an unconfirmed gate, existing global audio-offline behavior is used and
  published DMA remains quarantined; there is no retry from Drop or restoration
  of ambient mastering. Scoped stream stop itself never retires backing.
- A first native fixed image verified safe register retirement but shortened
  the second recorded bounded tone (0.413 s), revealing that an immediate
  global reset can discard codec/backend buffered PCM even after a DMA fence.
  The final one-shot completion fence therefore follows two silent descriptors
  rather than one, with a final silent guard against wrap. The streaming
  final drain allows bounded zero-filled ring periods before global reset.
  Writer lead/short-write and exclusive-session semantics remain unchanged.

## Host gates

Four actual `ownership::reset_and_clear` host fixture tests pass: inherited
active rings and all eight stream addresses, exact reset/BME-before-clear order,
unconfirmed reset or BME-off (no pointer writes), stuck ring or pointer, missing
or changed/zero/all-ones GCAP. Existing four cursor tests pass unchanged.

```
rustc --edition 2021 --test tools/test_hda_ownership_host.rs -o /tmp/hda-owner
/tmp/hda-owner
rustc --edition 2021 --test tools/test_hda_cursor_host.rs -o /tmp/hda-cursor
/tmp/hda-cursor
```

## Final native evidence

Exact repaired private ISO SHA256
`5dca2353cb7c61d2570eb6b973a234774d52d3e4c9d197ac00fff2fa543c7b0c`,
kernel ELF `d4b653f58100924e46f6ca51aec8d81b27634cfb002b4e2d4d8e66e7e5733f86`,
actual native stream fixture ELF
`15913ec7a3a291e7bff10d608ad02970c02ecad05ccb12ea1c740beaaa1adbbe`.
Same image for the following three positively waveform-qualified lanes:

| Emulated lane | Actual native and independent PCM result |
|---|---|
| q35 BIOS ICH9 8086:293e + hda-output, 4 vCPU | Strict QMP manifest verifies every inactive initial ring/position/8 stream BDL base, injected BME `0x0103 -> 0x0107`, then after each actual tone PCI `0x0103`, GCTL `0`, all 11 pairs of DMA base registers zero. Two native 24000-frame completions. WAV **440.00 Hz, 0.498 s, peak4096** both tones, both channels. |
| q35 OVMF UEFI Intel HDA 8086:2668 + hda-micro, 4 vCPU | Normal firmware lane, existing two-tone marker and independent WAV checker. Two actual 24000-frame completions and two proven retirements. WAV **440.00 Hz/0.498 s**, **439.50 Hz/0.455 s**, peak4096 both channels. |
| q35 BIOS ICH9 + hda-output `use-timer=off`, 4 vCPU | Actual native `/dev/audio` fixture opens exclusively (second simultaneous open rejected), writes two 120000-frame streams with multiple ring wraps, fsyncs, closes, reopens and exits code0. Two proven retirements. Documented QEMU WAV buffer 100 ms / timer 5 ms, backend-clocked codec route. Independent WAV **330.00 Hz, 2.498 s** and **550.00 Hz, 2.498 s**, peak4096, both channels. |

No panic, quarantine, user fault or forbidden marker in these lanes.

### Unqualified default long-stream waveform

The independent long-stream oracle was deliberately not weakened. With the
QEMU default HDA virtual-timer codec on this shared TCG host, the actual native
exclusive open/drain/close/reopen and both ownership retirements passed but
WAV duration failed: 2.242 s and 2.285 s (both correct final ramps). The exact
old kernel with the same newly built fixture also failed its independently
recorded waveform: three spans including an extra ~0.685 s 330 Hz segment.
Changing only WAV buffering (100 ms/5 ms) increased the repaired lengths to
2.370 s/2.456 s but still failed. A one-vCPU 100 ms/2 ms default-timer lane
also failed the span-count oracle. The QEMU-advertised `use-timer=off` alternate
codec mode with unchanged guest kernel and PCM criteria passed fully, as
recorded above. This isolates a configuration-dependent capture difference;
it does **not** close default-timer long-stream continuity, arbitrary TCG
load behavior, the existing full DWM compressed-format test, or physical audio.
The host kernel source is not changed to force a test result.

The private positive fixtures are reproducible without a full desktop build:
`tools/prepare_hda_claim_fixture.py` takes the real kernel, validated x86 root
archive, Limine distribution and optional actual native stream fixture ELF,
then verifies extracted boot payloads and EFI media. Build the fixture with
normal native Cargo flags from `tests/fixtures/hda-claim` and the existing target
`userspace/x86_64-unknown-none.json`; `tools/check_userspace_elf.py` verifies it.

BIOS bounded qualification: `tools/qemu_test.py --iso <private.iso>
--markers-file tools/hda_claim_markers.json --accel tcg --cpus 4
--qmp-transport stdio --workdir <private-dir> --boot-timeout 120 --timeout 150
--post-boot-delay 1 --linger 3 --qemu-arg=-nic --qemu-arg=none
--qemu-arg=-audiodev --qemu-arg=wav,id=pcm,path=<capture.wav>,out.frequency=48000,out.channels=2,out.format=s16
--qemu-arg=-device --qemu-arg=ich9-intel-hda,id=hda,addr=05.0
--qemu-arg=-device --qemu-arg=hda-output,bus=hda.0,audiodev=pcm --json`.
Verify actual recorded bytes with `test_audio_playback.samples` and
`test_audio_playback.check_tones` as the existing audio test does.
The strict QMP manifest is disposable q35 BIOS only and refuses an unexpected
initial ID, BAR, mask, or base readback; never use its injected BME on hardware.

For the fully verified streaming lane use the same private ISO with
`--markers-file tools/hda_claim_stream_markers.json`, `out.buffer-length=100000`
and `timer-period=5000` appended to the WAV audiodev, and
`use-timer=off` appended to the emulated hda-output codec option. Run
`python3 tools/check_hda_stream_recording.py <capture.wav>` independently;
marker success alone is not waveform success.
