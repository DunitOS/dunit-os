#!/usr/bin/env python3
"""Play multi-second audio files from DWM Terminal and verify the captured PCM."""

import argparse
import json
from pathlib import Path
import subprocess
import sys

from test_audio_playback import ROOT, RATE, samples


FORMAT_CASES = (
    ("wav", "pcm_s16le", 330),
    ("mp3", "libmp3lame", 440),
    ("flac", "flac", 550),
    ("ogg", "libvorbis", 660),
)


def fixtures(overlay):
    folder = overlay / "tmp"
    folder.mkdir(parents=True, exist_ok=True)
    for suffix, codec, frequency in FORMAT_CASES:
        subprocess.run(
            ["ffmpeg", "-nostdin", "-y", "-v", "error", "-f", "lavfi", "-i",
             f"sine=frequency={frequency}:sample_rate=44100:duration=3.3",
             "-c:a", codec, str(folder / f"track.{suffix}")],
            check=True,
        )
    (folder / "broken.mp3").write_bytes(b"not a media file")
    conf = overlay / "system/share/dwm/default.toml"
    conf.parent.mkdir(parents=True, exist_ok=True)
    default = (ROOT / "assets/dwm/default.toml").read_text()
    idle = "[startup]\nentries = []"
    if default.count(idle) != 1:
        raise ValueError("expected one default startup table")
    conf.write_text(default.replace(idle, '[startup]\nentries = ["gui_terminal"]'))


def markers_for_run():
    markers = json.loads((ROOT / "tools/dwm_release_markers.json").read_text())
    rejected = "play: /tmp/broken.mp3: cannot open or decode audio"
    markers["required"].append(rejected)
    markers["forbidden"] += [
        "play: PCM write", "play: PCM drain", "play: /dev/audio", "play: /tmp/broken.mp3: completed",
    ]
    actions = [{"wait_marker": "gui_terminal: surface presented OK", "timeout": 45},
               {"delay_ms": 900}]
    for suffix, _, _ in FORMAT_CASES:
        path = f"/tmp/track.{suffix}"
        completed = f"play: {path}: completed"
        markers["required"].append(completed)
        actions.extend([
            {"type_text": f"play {path}"},
            {"wait_marker": completed, "timeout": 25},
            {"delay_ms": 500},
        ])
    actions += [{"type_text": "play /tmp/broken.mp3"},
                {"wait_marker": rejected, "timeout": 15},
                {"delay_ms": 500}]
    markers["run"] = {"actions": actions}
    return markers


def verify_recording(capture):
    pcm = samples(capture)
    left, right = pcm[::2], pcm[1::2]
    if left != right:
        raise ValueError("a mono fixture did not reach both output channels equally")
    ranges = []
    last = -RATE
    for i, value in enumerate(left):
        if abs(value) < 128:
            continue
        if i - last > RATE // 60:
            ranges.append([i, i])
        ranges[-1][1] = i
        last = i
    if len(ranges) != len(FORMAT_CASES):
        raise ValueError(f"expected {len(FORMAT_CASES)} uninterrupted tracks, got {ranges}")
    for (first, last), (suffix, _, expected) in zip(ranges, FORMAT_CASES):
        track = left[first:last + 1]
        length = len(track) / RATE
        if not 3.23 <= length <= 3.42 or max(map(abs, track)) < 2000:
            raise ValueError(f"{suffix}: unexpected PCM duration/amplitude, {length:.3f} s")
        crossings = [i for i, (a, b) in enumerate(zip(track, track[1:])) if a <= 0 < b]
        frequency = RATE * (len(crossings) - 1) / (crossings[-1] - crossings[0])
        if abs(frequency - expected) > 2:
            raise ValueError(f"{suffix}: expected {expected} Hz, measured {frequency:.2f} Hz")
        print(f"[HDA-MUSIC] {suffix}: {length:.3f} s at {frequency:.2f} Hz")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--workdir", type=Path, default=ROOT / "build/audio-music")
    args = parser.parse_args()
    workdir = args.workdir.resolve()
    overlay = workdir / "overlay"
    fixtures(overlay)
    markers = workdir / "markers.json"
    markers.write_text(json.dumps(markers_for_run()))
    capture = workdir / "music.wav"
    subprocess.run([
        sys.executable, str(ROOT / "tools/qemu_test.py"), "--build",
        "--image-profile", "dwm", "--config", "limine_dwm.conf",
        "--initrd-overlay", str(overlay), "--markers-file", str(markers),
        "--ready-marker", "gui_server: desktop ready", "--workdir", str(workdir),
        "--uefi", "--accel", "tcg", "--cpus", "4", "--qmp-transport", "stdio",
        "--boot-timeout", "180", "--timeout", "260",
        "--qemu-arg=-audiodev",
        f"--qemu-arg=wav,id=pcm,path={capture},out.frequency=48000,out.channels=2,out.format=s16",
        "--qemu-arg=-device", "--qemu-arg=ich9-intel-hda,id=hda",
        "--qemu-arg=-device", "--qemu-arg=hda-micro,bus=hda.0,audiodev=pcm",
    ], cwd=ROOT, check=True)
    verify_recording(capture)


if __name__ == "__main__":
    main()
