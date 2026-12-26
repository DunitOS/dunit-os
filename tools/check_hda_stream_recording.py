#!/usr/bin/env python3
"""Verify native fixture PCM independently of its guest completion markers."""
import argparse
from pathlib import Path
from test_audio_playback import RATE, samples


def verify(path: Path) -> None:
    pcm = samples(path)
    left, right = pcm[::2], pcm[1::2]
    if left != right:
        raise ValueError("native stereo fixture channels differ")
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
        raise ValueError(f"expected two complete independent tones, got {spans}")
    for (first, last), expected in zip(spans, (330, 550)):
        tone = left[first:last+1]
        duration = len(tone) / RATE
        peak = max(map(abs, tone))
        crossings = [i for i, (a, b) in enumerate(zip(tone, tone[1:])) if a <= 0 < b]
        if len(crossings) < 2 or not 2.43 <= duration <= 2.53 or not 3500 <= peak <= 4500:
            raise ValueError(f"incomplete PCM tone: {duration:.3f} s, peak={peak}")
        frequency = RATE * (len(crossings)-1) / (crossings[-1]-crossings[0])
        if abs(frequency - expected) > 2:
            raise ValueError(f"expected {expected} Hz, measured {frequency:.2f} Hz")
        print(f"[HDA-STREAM-WAV] {frequency:.2f} Hz, {duration:.3f} s, peak={peak}, both channels")


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('capture', type=Path)
    verify(parser.parse_args().capture)
