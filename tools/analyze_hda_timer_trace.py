#!/usr/bin/env python3
"""Attribute the private native HDA fixture's PCM loss to logged QEMU overruns.

This is a diagnostic, NOT the ordinary waveform acceptance gate. It checks
actual contiguous emulated DMA advancement and exact captured sample equality
after removing only QEMU's explicitly traced full 8192-byte codec drops.
Unattributed missing, extra or changed samples fail this diagnostic too.
"""

import argparse
import json
from pathlib import Path
import re
from test_audio_playback import RATE, samples

FRAMES = 120_000
FRAME_BYTES = 4
PAYLOAD = FRAMES * FRAME_BYTES
RING = 131_072
PERIOD = 4096
QEMU_CODEC_BUFFER = 8192
THRESHOLD = 256

START = re.compile(r"st #4: start 1 \(ring buf 131072 bytes\)")
STOP = re.compile(r"st #4: stop 1\b")
DMA = re.compile(r"dma: entry (\d+), pos (\d+)/(\d+), copy (\d+)")
DELAY = re.compile(r"^audio_timer_delayed interval (\d+) ms$")


def trace_sessions(lines: list[str], drain_bytes: int) -> list[dict]:
    sessions = []
    current = None
    if not 0 <= drain_bytes < RING:
        raise ValueError("unexpected private fixture drain extent")
    for line in lines:
        if START.search(line):
            if current is not None:
                raise ValueError("overlapping native HDA stream starts")
            current = {"dma_bytes": 0, "dma_copies": 0, "overruns_at_bytes": [], "delays_ms": []}
            sessions.append(current)
            continue
        if STOP.search(line):
            if current is None:
                raise ValueError("native HDA stop without matching start")
            current = None
            continue
        if current is None:
            if DMA.search(line) or line.startswith("hda_audio_overrun st dac"):
                raise ValueError("DMA or DAC overrun outside a live traced session")
            continue
        match = DMA.search(line)
        if match:
            entry, offset, length, count = map(int, match.groups())
            expected = current["dma_bytes"] % RING
            if (not 0 <= entry < RING // PERIOD or not 0 <= offset < length
                    or length != PERIOD or entry * PERIOD + offset != expected
                    or not 0 < count <= length - offset or count % FRAME_BYTES):
                raise ValueError(f"discontinuous native emulated DMA at byte {current['dma_bytes']}: {line}")
            current["dma_bytes"] += count
            current["dma_copies"] += 1
        elif line == "hda_audio_overrun st dac":
            end = current["dma_bytes"]
            last = current["overruns_at_bytes"]
            if end < QEMU_CODEC_BUFFER or (last and end - last[-1] < QEMU_CODEC_BUFFER):
                raise ValueError("overlapping/impossible full codec drop")
            last.append(end)
        else:
            delay = DELAY.match(line)
            if delay:
                current["delays_ms"].append(int(delay.group(1)))
    if current is not None or len(sessions) != 2:
        raise ValueError("expected exactly two completed traced hardware sessions")
    for session in sessions:
        actual = session["dma_bytes"]
        target = PAYLOAD + drain_bytes
        if not target <= actual < target + RING:
            raise ValueError(f"DMA did not cover target or consumed an extra ring: {actual} vs {target}")
        session["dma_target_bytes"] = target
        session["extra_past_target_bytes"] = actual - target
        session["ring_wraps"] = actual // RING
    return sessions


def div_toward_zero(value: int, divisor: int) -> int:
    return (abs(value) // divisor) * (-1 if value < 0 else 1)


def reference(frequency: int) -> list[int]:
    """Independent integer expression of the known native diagnostic triangle."""
    ramp = RATE // 100
    return [div_toward_zero((abs(i * frequency % RATE - RATE // 2) * 4 * 4096 // RATE - 4096)
                            * min(i, FRAMES - 1 - i, ramp), ramp) for i in range(FRAMES)]


def trim(tone: list[int]) -> list[int]:
    audible = [i for i, sample in enumerate(tone) if abs(sample) >= THRESHOLD]
    if not audible:
        raise ValueError("expected audible tone")
    return tone[audible[0]:audible[-1] + 1]


def capture_spans(capture: Path) -> list[list[int]]:
    pcm = samples(capture)
    left, right = pcm[::2], pcm[1::2]
    if left != right:
        raise ValueError("native stereo fixture channels differ")
    spans = []
    last = -RATE
    for i, value in enumerate(left):
        if abs(value) < THRESHOLD:
            continue
        if i - last > RATE // 40:
            spans.append([i, i])
        spans[-1][1] = i
        last = i
    if len(spans) != 2:
        raise ValueError(f"unattributed waveform segmentation: {spans}")
    return [list(left[first:last + 1]) for first, last in spans]


def compare(sessions: list[dict], tones: list[list[int]]) -> dict:
    if len(sessions) != 2 or len(tones) != 2:
        raise ValueError("expected two fixture sessions and captures")
    result = []
    for frequency, session, actual in zip((330, 550), sessions, tones):
        original = reference(frequency)
        dropped = set()
        for end in session["overruns_at_bytes"]:
            # QEMU hda_audio_output_cb discards its *entire* full staging
            # buffer, after intel_hda_xfer already advanced stream DMA.
            dropped.update(range(max(0, (end - QEMU_CODEC_BUFFER) // FRAME_BYTES),
                                 min(FRAMES, end // FRAME_BYTES)))
        expected = trim([value for index, value in enumerate(original) if index not in dropped])
        full = trim(original)
        if actual != expected:
            mismatch = next((i for i, (a, b) in enumerate(zip(actual, expected)) if a != b), None)
            raise ValueError(f"unattributed PCM at {frequency} Hz: captured {len(actual)}, "
                             f"expected {len(expected)}, first mismatch={mismatch}")
        result.append({**session, "frequency_hz": frequency, "audible_frames_original": len(full),
                       "audible_frames_captured": len(actual), "payload_frames_discarded_by_qemu": len(dropped),
                       "full_original_pcm": not dropped, "exact_pcm_after_qemu_drops": True})
    return {"diagnostic_exact": True, "full_pcm": all(s["full_original_pcm"] for s in result), "sessions": result}


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("trace", type=Path, help="QEMU stderr with controller debug=3 and HDA trace events")
    parser.add_argument("capture", type=Path)
    parser.add_argument("--drain-bytes", type=int, default=32768, help="old baseline used 8192, repaired fixture 32768")
    args = parser.parse_args()
    sessions = trace_sessions(args.trace.read_text().splitlines(), args.drain_bytes)
    receipt = compare(sessions, capture_spans(args.capture))
    print(json.dumps(receipt, indent=2))


if __name__ == "__main__":
    main()
