#!/usr/bin/env python3
"""Check two guest HDA transfers against PCM captured by QEMU's WAV backend."""

import argparse
from array import array
from pathlib import Path
import struct
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
RATE = 48_000


def samples(path):
    data = path.read_bytes()
    # QEMU may leave RIFF and data lengths at zero when it quits through QMP.
    # Validate the fixed QEMU PCM header and read the actual complete frames.
    if (len(data) < 44 or data[:4] != b"RIFF" or data[8:16] != b"WAVEfmt "
            or struct.unpack_from("<IHHIIHH", data, 16)
            != (16, 1, 2, RATE, RATE * 4, 4, 16)
            or data[36:40] != b"data" or (len(data) - 44) % 4):
        raise ValueError("expected a 48 kHz stereo S16_LE QEMU recording")
    declared = struct.unpack_from("<I", data, 40)[0]
    if declared not in (0, len(data) - 44):
        raise ValueError("recording length disagrees with the WAV header")
    pcm = array("h", data[44:])
    if sys.byteorder != "little":
        pcm.byteswap()
    return pcm


def check_tones(pcm):
    left, right = pcm[::2], pcm[1::2]
    if left != right:
        raise ValueError("the diagnostic tone did not reach both channels equally")
    spans = []
    last = -RATE
    for i, value in enumerate(left):
        if abs(value) < 256:
            continue
        if i - last > RATE // 40:
            spans.append([i, i])
        spans[-1][1] = i
        last = i
    if len(spans) != 2:
        raise ValueError(f"expected two separate tones, got {spans}")
    for start, end in spans:
        section = left[start:end + 1]
        peak = max(map(abs, section))
        crossings = [i for i, (a, b) in enumerate(zip(section, section[1:])) if a <= 0 < b]
        if not 0.45 <= len(section) / RATE <= 0.51 or not 3500 <= peak <= 4500 or len(crossings) < 2:
            raise ValueError(f"unexpected tone length, amplitude or silence: {len(section)}, {peak}")
        frequency = RATE * (len(crossings) - 1) / (crossings[-1] - crossings[0])
        if not 438 <= frequency <= 442:
            raise ValueError(f"expected a 440 Hz tone, measured {frequency:.2f} Hz")
        print(f"[HDA-WAV] {frequency:.2f} Hz, {len(section) / RATE:.3f} s, peak={peak}, both channels")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reuse-image", action="store_true")
    parser.add_argument("--uefi", action="store_true")
    parser.add_argument("--controller", choices=("intel-hda", "ich9-intel-hda"), default="ich9-intel-hda")
    parser.add_argument("--codec", choices=("hda-output", "hda-micro"), default="hda-output")
    parser.add_argument("--workdir", type=Path, default=ROOT / "build/audio")
    args = parser.parse_args()
    workdir = args.workdir.resolve()
    workdir.mkdir(parents=True, exist_ok=True)
    capture = workdir / "playback.wav"
    command = [
        sys.executable, str(ROOT / "tools/qemu_test.py"),
        "--markers-file", str(ROOT / "tools/audio_playback_markers.json"),
        "--accel", "tcg", "--cpus", "4", "--qmp-transport", "stdio",
        "--workdir", str(workdir), "--boot-timeout", "180", "--timeout", "240",
        "--cmd-timeout", "30", "--post-boot-delay", "2", "--settle", "3",
        "--qemu-arg=-audiodev",
        f"--qemu-arg=wav,id=pcm,path={capture},out.frequency=48000,out.channels=2,out.format=s16",
        "--qemu-arg=-device", f"--qemu-arg={args.controller},id=hda",
        "--qemu-arg=-device", f"--qemu-arg={args.codec},bus=hda.0,audiodev=pcm",
    ]
    command += ["--iso", "build/dunit_minimal.iso"] if args.reuse_image else ["--build", "--variant", "minimal"]
    if args.uefi:
        command.append("--uefi")
    subprocess.run(command, cwd=ROOT, check=True)
    serial = (workdir / "qemu-serial.full.log").read_text()
    if serial.count("[HDA] PCM completed frames=24000") != 2:
        raise ValueError("both playback operations must finish and stop in the guest")
    check_tones(samples(capture))


if __name__ == "__main__":
    main()
