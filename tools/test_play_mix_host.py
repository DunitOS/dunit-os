#!/usr/bin/env python3
"""Check real media decoding and exact two-source S16 PCM through a host-only sink."""

import itertools
import os
from pathlib import Path
import shlex
import struct
import subprocess
import tempfile
import unittest
import wave

ROOT = Path(__file__).resolve().parents[1]
RATE = 48000


def pcm_bytes(frames):
    return b"".join(struct.pack("<hh", *frame) for frame in frames)


def wave_file(path, frames):
    with wave.open(str(path), "wb") as writer:
        writer.setparams((2, 2, RATE, 0, "NONE", "not compressed"))
        writer.writeframes(pcm_bytes(frames))


def sum_audio(a, b):
    def saturating_add(x, y):
        return max(-32768, min(32767, x + y))

    return pcm_bytes(
        (saturating_add(al, bl), saturating_add(ar, br))
        for (al, ar), (bl, br) in itertools.zip_longest(a, b, fillvalue=(0, 0))
    )


class PlayMixTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temp = tempfile.TemporaryDirectory(prefix="dunit-play-host-")
        cls.addClassCleanup(temp.cleanup)
        cls.root = Path(temp.name)
        cls.app = cls.root / "play"
        subprocess.run(
            [*shlex.split(os.environ.get("CC", "cc")), "-std=c11", "-O2",
             "-I", str(ROOT / "third_party/audio-decoding"),
             str(ROOT / "userspace/system_apps/play/main.c"),
             str(ROOT / "tools/fixtures/play_pcm_sink.c"),
             "-Wl,--wrap=open,--wrap=write,--wrap=fsync", "-lm", "-o", str(cls.app)],
            check=True,
        )
        cls.first = [(30000 if i % 2 else -30000, i % 2000 - 1000) for i in range(1109)]
        cls.second = [(12000 if i % 4 < 2 else -12000, 11000 + i % 1500) for i in range(2413)]
        cls.a, cls.b = cls.root / "a.wav", cls.root / "b.wav"
        wave_file(cls.a, cls.first)
        wave_file(cls.b, cls.second)

    def run_app(self, *args, fail_write=False):
        output = self.root / (self._testMethodName + ".raw")
        env = dict(os.environ, DUNIT_TEST_PCM_PATH=str(output))
        env.pop("DUNIT_TEST_PCM_FAIL_WRITE", None)
        if fail_write:
            env["DUNIT_TEST_PCM_FAIL_WRITE"] = "1"
        result = subprocess.run([self.app, *args], env=env, capture_output=True, text=True, timeout=5)
        return result, output

    def check_mix(self, first, second):
        result, output = self.run_app("--mix", first, second)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, "play: mix: completed 2413 frames at 48000 Hz\n")
        self.assertEqual(output.read_bytes(), sum_audio(self.first, self.second))

    def test_saturated_overlap_and_right_tail(self):
        self.check_mix(self.a, self.b)

    def test_saturated_overlap_and_left_tail(self):
        self.check_mix(self.b, self.a)

    def test_single_file_keeps_its_samples_and_completion(self):
        result, output = self.run_app(self.a)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("completed 1109 frames at 48000 Hz", result.stdout)
        self.assertEqual(output.read_bytes(), pcm_bytes(self.first))

    def test_missing_second_file_never_opens_sink(self):
        missing = self.root / "missing.wav"
        result, output = self.run_app("--mix", self.a, missing)
        self.assertEqual(result.returncode, 1)
        self.assertIn(f"{missing}: cannot open or decode audio", result.stderr)
        self.assertFalse(output.exists())

    def test_mix_requires_two_files(self):
        result, output = self.run_app("--mix", self.a)
        self.assertEqual(result.returncode, 2)
        self.assertIn("play --mix FIRST SECOND", result.stderr)
        self.assertFalse(output.exists())

    def test_underrun_reports_only_accepted_frames(self):
        result, output = self.run_app("--mix", self.a, self.b, fail_write=True)
        self.assertEqual(result.returncode, 1)
        self.assertIn("PCM write after 257 submitted frames: audio buffer underrun", result.stderr)
        self.assertEqual(output.read_bytes(), sum_audio(self.first, self.second)[:257 * 4])


if __name__ == "__main__":
    unittest.main()
