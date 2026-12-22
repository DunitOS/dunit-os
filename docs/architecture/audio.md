# Audio playback

Open DWM Terminal and run `play /assets/audio/demo.ogg` for a short built-in
melody. Pass the path to a file available in Dunit to play your own audio.
The DWM image includes `play`. Minimal provides the `audio test` hardware
diagnostic. [ThinkPad X390 record](bare-metal-io.md#intel-hda-playback)

```text
play /assets/audio/demo.ogg
play "/persist/Music/Example.flac"
```

`play` decodes WAV, MP3, native FLAC and Ogg Vorbis in its own process. It
converts the input sample rate and channel layout to 48 kHz stereo signed
16-bit PCM. An Ogg container must carry Vorbis. AAC/M4A and Opus need additional
decoders.

Use `play --mix FIRST SECOND` to start two local files together in one player:

```text
play --mix /assets/audio/demo.ogg "/persist/Music/Example.flac"
```

Both decoders output 48 kHz stereo S16. The player adds matching samples with
saturation at the signed 16-bit range; the longer track continues at its own
level. Decoding uses two bounded 1024-frame buffers and playback still owns one
exclusive `/dev/audio` session. This is local two-file mixing, not a way for
independent processes to share the device.

`python3 tools/test_play_mix_host.py` checks the real decoding and exact overlap,
clipping, tail and short-write behavior against an independent PCM reference.
The host fixture writes to a disposable file, not an audio device.

The live root includes files from the initrd. A custom image can include a
track by placing it under `overlay/music/` and building a DWM image with
`--initrd-overlay overlay`. The track then appears under `/music/`. Use
`/persist` when the file is already present on a mounted DunitFS volume.
Ventoy's data partition is outside the live filesystem.
[Image build options](../build-images.md#verify)

## PCM device

`/dev/audio` accepts one write-only session at a time. Open returns `EBUSY`
while another stream or recovery diagnostic owns the device. Write interleaved
stereo S16_LE frames at 48 kHz, using a multiple of four bytes. Account for
short writes and retry `EAGAIN` after a short sleep. `fsync` begins the final
drain and returns `EAGAIN` until playback completes. Close releases the session.
Closing early, including process exit, cancels queued audio.

The kernel owns codec routing, buffer descriptors and a 128 KiB DMA ring.
The deferred PIT path retires consumed periods using the HDA DMA position
buffer. It falls back to the link position register if the DMA position does
not advance at startup. Position updates are checked against elapsed time so
an isolated backward reading cannot retire a complete buffer. An underrun
ends the session with `EPIPE`. A stalled cursor or controller fault ends it
with `EIO`. The Terminal reports the number of frames submitted before an
error, and the kernel serial log records the cursor and stream status.
Driver teardown waits for DMA quiescence before releasing pages. The existing
one-shot hardware diagnostic shares the same controller setup and exclusion.
Mixing multiple clients, capture and interrupt-driven playback remain open.
[Driver](../../kernel/src/drivers/audio/mod.rs)

Run `python3 tools/test_audio_music.py` with FFmpeg available to check
playback from DWM Terminal. The test creates 44.1 kHz files in four formats
and examines QEMU's recorded PCM for uninterrupted resampled output.
[Native music test](../../tools/test_audio_music.py)

Run the host cursor regressions with `rustc --edition=2021 --test
tools/test_hda_cursor_host.rs -o /tmp/test-hda-cursor` and
`/tmp/test-hda-cursor`.
