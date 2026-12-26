# Native HDA default-QEMU long PCM diagnosis, 2026-12-26

Follow-up to [HDA DMA ownership](hda-ownership-2026-12-26.md). This is a
strict diagnosis, not a production workaround or a changed waveform gate.
No kernel/SDK/ABI changes. The default-timer QEMU full-waveform gate is still
unqualified; ordinary `check_hda_stream_recording.py` remains unchanged.

## Exact emulator mechanism

QEMU 10.0.13 upstream primary source (Debian QEMU reports `10.0.13` in these
runs):

- [`hw/audio/hda-codec.c`, v10.0.13, output timer/callback](https://github.com/qemu/qemu/blob/v10.0.13/hw/audio/hda-codec.c#L302-L370): the timer pulls DMA data into an 8192-byte codec staging buffer. On a completely full buffer the output callback explicitly discards that buffer, resets its read/write cursor and timer start, and emits `hda_audio_overrun` without delivering those samples to the host audio backend. At 48 kHz stereo S16, one such event is exactly 8192 / 4 = 2048 frames (42.667 ms).
- [`hw/audio/intel-hda.c`, v10.0.13, `intel_hda_xfer`](https://github.com/qemu/qemu/blob/v10.0.13/hw/audio/intel-hda.c#L396-L464): the actual emulated BDL transfers advance its descriptor offset and LPIB (and the position-buffer register when enabled) before the codec output callback can discard data. Controller `debug=3` reports every descriptor position/length/copy and stream start/stop.
- [`audio/audio.c`, v10.0.13, audio timer](https://github.com/qemu/qemu/blob/v10.0.13/audio/audio.c#L843-L857): the audio scheduler emits `audio_timer_delayed` when successive callbacks are sufficiently late. The default audio timer period is 10 ms (configuration at L2112). The native logs contain intervals up to 73 ms, longer than the small codec staging buffer's audio extent. This shows an observable scheduling/overrun mechanism, not a claim about a physical HDA FIFO or a deterministic hosts' scheduling bound.
- [`hw/audio/hda-codec.c`, `hda_audio_compat_output_cb` and codec mode](https://github.com/qemu/qemu/blob/v10.0.13/hw/audio/hda-codec.c#L399-L504): `use-timer=off` chooses the alternate backend-driven callback, rather than the timer staging buffer. It is an advertised QEMU codec property. It is only an alternate qualification route and not forced by DunitOS.

Primary upstream files were read directly from the v10.0.13 tag, with hashes
recorded in the proof (not imported into the DunitOS MIT source). Native QEMU
events and controller traces below independently verify the relevant behavior.

## Actual paired DMA and PCM accounting

The existing native fixture writes 120000 48 kHz stereo S16 frames for each
330 and 550 Hz triangle (480000 bytes each), tests exclusive open, fsync drain,
close/reopen, then prints completion. The previous kernel's drain target was
488192 bytes; the reviewed HDA ownership kernel's target is 512768 bytes
(including post-payload silence). Every run below used the same actual native
fixture binary, guest q35 BIOS, 512 MiB/4 vCPU, TCG, ICH9 8086:293e, and event
trace/controller debug. No guest-side instrumentation or new driver policy was
added. All guest lifecycle markers passed.

| Actual native lane | DMA bytes 330 / 550 | Ring wraps / cursor discontinuities | Logged codec overruns 330 / 550 | Audible frames removed by QEMU 330 / 550 | Captured audible frames 330 / 550 |
|---|---:|---|---|---|---:|
| Original baseline kernel, default WAV/codec | 489328 / 489848 | 3 each / **0** | 5 / 10 | 10240 / 20480 | 109648 / 99442 |
| Repaired kernel, default WAV/codec | 514072 / 513944 | 3 each / **0** | 1 / 1 | 2048 / 2048 | 117840 / 117874 |
| Repaired kernel, 100 ms WAV buffer setting / 5 ms audio timer, `use-timer=on` | 514108 / 516044 | 3 each / **0** | 0 / 1 (the latter entirely in drain silence) | 0 / 0 | 119888 / 119922 |
| Same settings, `use-timer=off` | 513792 / 513280 | 3 each / **0** | 0 / 0 | 0 / 0 | 119888 / 119922 |

The native fixture's natural ramp threshold yields 119888 (330 Hz) and 119922
(550 Hz) audible reference frames, not a hardcoded assumed duration of the
whole WAV. `tools/analyze_hda_timer_trace.py` independently reconstructs the
fixture triangle's exact integer values, verifies every logged BDL transfer
against its expected modulo position with 4096-byte descriptors, and removes
**only** the preceding full 8192 bytes at an actual QEMU `hda_audio_overrun`
event. It rejects unexplained missing, additional, changed, split or mismatched
stereo samples, duplicate/impossible drops, DMA outside the expected session,
discontinuous descriptors, and completion without the actual payload/drain.
The resulting expected **complete sample sequences**, not just lengths or
frequencies, match the actual captured WAV exactly in every lane above:
zero differing samples. For default-new the dropped DMA intervals end at
400224 and 262496 bytes, respectively; old-default events remove five and ten
full buffers inside the audible region. The timer-on buffered lane's one drop
ends at 495072 bytes, after the 480000-byte payload, entirely in silence.

Therefore the specifically traced missing PCM is independently accounted for
by the QEMU codec's explicit post-DMA staging buffer discard, not discontinuous
guest ring advancement. These real emulated transfer logs show no guest ring
skip or extra wrap in the compared lanes; this is not physical DMA evidence.
The exact-accounting receipt distinguishes `diagnostic_exact=true` from
`full_pcm=false`. Even when the original duration tolerance lets the latest
one-overrun default run pass, it is **not** full original PCM.

An earlier default-timer capture had an unexplained additional split tone span
and did not record DMA offsets. The source-stage HDA ownership proof records
this and other waveform failures. This diagnosis does not retroactively label
those untraced extra spans as an emulator drop or a driver bug: simultaneous
DMA and codec traces would be needed if that separate anomaly recurs.

## Reproduction

Use the exact private images (built in the HDA ownership verification):

- Original kernel + same native stream fixture ISO SHA256
  `c222340356cb1199f76c4b9760a22d78c5066964fd68a7275f0b7db134a89df0`.
- Repaired HDA ISO SHA256
  `5dca2353cb7c61d2570eb6b973a234774d52d3e4c9d197ac00fff2fa543c7b0c`.
- Native fixture ELF SHA256
  `15913ec7a3a291e7bff10d608ad02970c02ecad05ccb12ea1c740beaaa1adbbe`.

Trace event file (existing QEMU tracepoints, not guest changes):

```
hda_audio_running
hda_audio_format
hda_audio_adjust
hda_audio_overrun
audio_timer_delayed
```

Run the existing `tools/qemu_test.py` private stream fixture with
`--markers-file tools/hda_claim_stream_markers.json`, q35 BIOS, 4 vCPU and
isolated `-nic none`, WAV output as documented for HDA ownership. Pass
`--qemu-arg=-trace --qemu-arg=events=<event-file>` and append `debug=3` to
`ich9-intel-hda,id=hda,addr=05.0`. Do not send trace to a separate file: the
normal QEMU stderr log interleaves codec drop and controller DMA events.
For the old isolated fixture run only its two actual completion markers, not
new ownership-specific markers absent from the old kernel. For the controlled
pair set `out.buffer-length=100000,timer-period=5000` on WAV audiodev and
`use-timer=on` or `use-timer=off` on hda-output as described in the table.
Then independently run:

```
python3 tools/analyze_hda_timer_trace.py <run>/qemu-stderr.log <run>/playback.wav
python3 tools/check_hda_stream_recording.py <run>/playback.wav
python3 tools/test_hda_timer_trace.py
```

Use `--drain-bytes 8192` with the old kernel only. Four host analyzer tests
pass, including rejection of unlogged modified PCM, out-of-order/outside DMA,
and overlapping codec drops. The diagnosis tool may succeed in accounting for
a waveform deficit, which is not the independent full-PCM acceptance gate.
No QEMU codec buffer/discard behavior is modified or hidden by the kernel.
