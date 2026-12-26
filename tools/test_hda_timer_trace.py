#!/usr/bin/env python3
"""Negative accounting tests; positive proof comes from actual native logs."""
import unittest
from analyze_hda_timer_trace import FRAME_BYTES, PAYLOAD, PERIOD, RING, compare, reference, trace_sessions, trim


class TimerTraceTests(unittest.TestCase):
    @staticmethod
    def lines():
        output = []
        for _ in range(2):
            output.append("ich9-intel-hda: st #4: start 1 (ring buf 131072 bytes)")
            position = 0
            while position < PAYLOAD + 32768:
                entry = position % RING // PERIOD
                offset = position % PERIOD
                count = min(PERIOD-offset, PAYLOAD+32768-position)
                output.append(f"ich9-intel-hda: dma: entry {entry}, pos {offset}/4096, copy {count}")
                position += count
            output.append("ich9-intel-hda: st #4: stop 1")
        return output

    def test_exact_contiguous_dma_and_unmodified_pcm(self):
        sessions = trace_sessions(self.lines(), 32768)
        self.assertEqual([s["dma_bytes"] for s in sessions], [PAYLOAD+32768]*2)
        receipt = compare(sessions, [trim(reference(330)), trim(reference(550))])
        self.assertTrue(receipt["full_pcm"])

    def test_non_contiguous_or_extra_irq_copy_is_rejected(self):
        data = self.lines()
        data[1] = data[1].replace("pos 0/", "pos 4/")
        with self.assertRaisesRegex(ValueError, "discontinuous"):
            trace_sessions(data, 32768)
        data = self.lines()
        data.append("ich9-intel-hda: dma: entry 0, pos 0/4096, copy 4096")
        with self.assertRaisesRegex(ValueError, "outside"):
            trace_sessions(data, 32768)

    def test_exact_logged_drop_not_a_full_pcm_pass(self):
        data = self.lines()
        data.insert(3, "hda_audio_overrun st dac") # exactly first 8192 payload bytes discarded
        sessions = trace_sessions(data, 32768)
        tones = [trim(reference(330)[8192//FRAME_BYTES:]), trim(reference(550))]
        receipt = compare(sessions, tones)
        self.assertTrue(receipt["diagnostic_exact"])
        self.assertFalse(receipt["full_pcm"])
        self.assertEqual(receipt["sessions"][0]["payload_frames_discarded_by_qemu"], 2048)
        tones[0][len(tones[0])//2] += 1
        with self.assertRaisesRegex(ValueError, "unattributed PCM"):
            compare(sessions, tones)

    def test_overlapping_drops_are_rejected(self):
        data = self.lines()
        data[3:3] = ["hda_audio_overrun st dac", "hda_audio_overrun st dac"]
        with self.assertRaisesRegex(ValueError, "overlapping"):
            trace_sessions(data, 32768)


if __name__ == "__main__":
    unittest.main()
