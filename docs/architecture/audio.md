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

The kernel owns codec routing, buffer descriptors and a 64 KiB DMA ring.
The deferred PIT path monitors link position and retires consumed periods.
An underrun or controller fault stops the stream and makes I/O return an error.
Driver teardown waits for DMA quiescence before releasing pages. The existing
one-shot hardware diagnostic shares the same controller setup and exclusion.
Mixing multiple clients, capture and interrupt-driven playback remain open.
[Driver](../../kernel/src/drivers/audio/mod.rs)

Run `python3 tools/test_audio_music.py` with FFmpeg available to check
playback from DWM Terminal. The test creates 44.1 kHz files in four formats
and examines QEMU's recorded PCM for uninterrupted resampled output.
[Native music test](../../tools/test_audio_music.py)
