# P4 native service checkpoints

Three independent fixtures passed on the Full developer image at
`a988109324786fc3df2738fe6dad403fa10a996a` with QEMU TCG, serial and stdio QMP.
The exercised ISO SHA-256 was
`ad3df8c67955bfe7fae6ee66857b07ae6c6fa946650b0dccb16eb04ed62e8247`.
The actual archive was checked against the stock tree and the exact fixture
files. The result applies to those binaries and emulator paths, not a
rebuilt release image, every machine, or all P4 services.

| Scope | Observed result |
| --- | --- |
| [Two-file PCM playback](../architecture/audio.md#pcm-device) | The default virtual HDA path captured one exact aligned 48 kHz stereo S16 mix: 112,800 overlap frames and 40,800 unchanged tail frames, starting at capture frame zero. The app exited zero. No codec-overrun or delayed-audio-timer trace event was observed in this run. The earlier capture missing a 2,048-frame span remains a failure; the cause was not established. No alternate timer setting, driver change or multi-client mixer is qualified. |
| [PIE and DSO crash attribution](../sdk/native-crash-buildid.md) | The offline decoder resolved separate captured faults to `dunit_crash_pie_point` (PIE ELF address `0x1444`) and `dunit_crash_dso_point` (DSO ELF address `0x1004`) using the build IDs of the exact native inputs. The following stock `exit_test` returned its expected status 7 with clean VFS handles. This is not a backtrace, persistent crash reporter, or GDB stub. |
| [Wrapped whole-grapheme font fallback](../sdk/font-catalog.md) | The native probe loaded the exact shipped DejaVu Sans and Mono, matched independently rendered mixed font pixels and visual rows, and checked caret affinities at the wrap boundary. The app exited zero with clean VFS handles. This qualifies bounded opted-in wrapping/fallback, not shaping or bidirectional layout. |

The audio capture SHA-256 is
`fe68a252ce77b53482392aeb523c072266485a90f1812b205a95b9d45541ce23`.
The stable crash JSON SHA-256 is
`7466f84f519934420d7bb12e9bef444b9880d9592eb35855657b51a98b9e36b6`.
The [native font replay](p4-desktop-fixtures.md) documents how to rebuild the
same source fixture, not a promise of byte-identical ELFs.
