#!/usr/bin/env python3
"""Host assertions for G2's opt-in evidence; no guest, devices, or fixture build."""
import os
import re
from pathlib import Path
import subprocess
import tempfile
import unittest

from scanout_scene_work import evidence, parse, platform, NO_DRAW, RESTORED

GEOMETRY = (1920, 1080)
PATCH = (800, 400, 160, 100)
FULL = 1920 * 1080


def line(seq, event, frames, cursor, paints, presents, accepted, direct, area, rect=""):
    return (f"[STDOUT] [SCANOUT-WORK] seq={seq} event={event} frames={frames} cursor={cursor} "
            f"paints={paints} presents={presents} accepted={accepted} direct_presents={direct} "
            f"logical_pixels={area}{rect}")


def virtio(scroll_backing="same", scroll_full=False):
    full_rect = " rect=0,0,1920,1080 full=1 backing=initial"
    scroll_rect = "0,0,1920,1080" if scroll_full else "800,400,160,100"
    scroll_area = FULL if scroll_full else 16000
    return "\n".join((
        line(0, "start", 0, 0, 0, 0, 0, 0, 0),
        line(1, "promote", 12, 1, 2, 3, 3, 1, FULL, full_rect),
        "[STDOUT] " + NO_DRAW,
        line(2, "overlay-open", 45, 18, 2, 3, 3, 1, FULL),
        line(3, "demote", 46, 18, 3, 4, 4, 1, FULL),
        line(4, "overlay-close", 60, 18, 4, 5, 5, 1, FULL),
        line(5, "promote", 62, 18, 4, 6, 6, 2, FULL * 2, full_rect),
        line(6, "direct-present", 71, 18, 4, 7, 7, 3, FULL * 2 + scroll_area,
             f" rect={scroll_rect} full={int(scroll_full)} backing={scroll_backing}"),
        line(7, "demote", 75, 18, 5, 8, 8, 3, FULL * 2 + scroll_area),
        "[STDOUT] " + RESTORED,
    ))


def timed(trace, missed_at=None):
    """Model one unavailable monotonic sample without lowering accepted work."""
    def add_timing(match):
        accepted = int(match[1])
        measured = accepted - int(missed_at is not None and accepted >= missed_at)
        return f"{match[0]} timed_presents={measured} present_ns={measured * 10}"
    return re.sub(r"accepted=([0-9]+) direct_presents=[0-9]+ logical_pixels=[0-9]+",
                  add_timing, trace)


def with_legacy(trace, counts):
    """Inject cumulative legacy byte observations, leaving old receipts unchanged."""
    def add_legacy(match):
        repack, requested, accepted = next(counts)
        return (f"{match[0]} repack_bytes={repack} legacy_requested_bytes={requested} "
                f"legacy_accepted_bytes={accepted}")
    return re.sub(r"timed_presents=[0-9]+ present_ns=[0-9]+", add_legacy, trace)


class WorkEvidence(unittest.TestCase):
    def test_parser_accounts_exact_multi_region_submissions_without_same_resource_claim(self):
        trace = virtio().replace("logical_pixels=4163200", "logical_pixels=4155392").replace(
            "rect=800,400,160,100 full=0 backing=same",
            "rects=64,64,64,64;1680,880,64,64 full=0 backing=retained")
        update = next(r for r in parse(trace, GEOMETRY) if r.event=="direct-present")
        self.assertEqual(update.rects, ((64,64,64,64),(1680,880,64,64)))
        self.assertIsNone(update.rect)
        self.assertEqual(update.backing,"retained")
        for bad in (trace.replace("4155392","4155393"),
                    trace.replace("rects=","rect="),
                    trace.replace("1680,880,64,64","2000,880,64,64"),
                    trace.replace("full=0 backing=retained","full=1 backing=retained")):
            with self.assertRaises(ValueError):
                parse(bad,GEOMETRY)

    def test_retained_mapping_does_not_certify_same_active_resource(self):
        accepted = evidence(virtio("retained"), "virtio", PATCH, GEOMETRY)
        self.assertEqual(accepted["qualification"], "passed")
        self.assertEqual(accepted["scroll_backing"], "retained")
        self.assertFalse(accepted["same_backing_partial"]["observed"])
        self.assertEqual(accepted["same_backing_partial"]["status"], "open")

    def test_guest_trace_uses_production_source(self):
        src = Path(__file__).with_name("test_scanout_diagnostics_host.rs")
        with tempfile.TemporaryDirectory(prefix="scanout-trace-") as folder:
            test = Path(folder) / "trace"
            subprocess.run([os.environ.get("RUSTC", "rustc"), "--edition=2021", "--test",
                            "-Dwarnings", str(src), "-o", str(test)], check=True)
            subprocess.run([str(test)], check=True, timeout=30)

    def test_disabled_profiler_path_does_not_allocate_read_clock_or_log(self):
        src = Path(__file__).with_name("fixtures") / "scanout_profiler_host.rs"
        with tempfile.TemporaryDirectory(prefix="scanout-profiler-") as folder:
            test = Path(folder) / "profiler"
            subprocess.run([os.environ.get("RUSTC", "rustc"), "--edition=2021", "-Dwarnings",
                            str(src), "-O", "-o", str(test)], check=True)
            subprocess.run([str(test)], check=True, timeout=30)

    def test_original_profiler_unit_tests_compile_with_production_module(self):
        src = Path(__file__).with_name("fixtures") / "scanout_profiler_host.rs"
        with tempfile.TemporaryDirectory(prefix="dwm-profiler-test-") as folder:
            test = Path(folder) / "profiler"
            subprocess.run([os.environ.get("RUSTC", "rustc"), "--edition=2021", "--test",
                            "-Dwarnings", str(src), "-o", str(test)], check=True)
            subprocess.run([str(test)], check=True, timeout=30)

    def test_virtio_positive_and_bochs_fallback(self):
        accepted = evidence(virtio(), "virtio", PATCH, GEOMETRY)
        self.assertEqual(accepted["qualification"], "passed")
        self.assertEqual(accepted["cursor_only"]["cursor"], 17)
        self.assertEqual(accepted["cursor_only"]["paints"], 0)
        self.assertEqual(accepted["scroll_rectangle"], PATCH)
        self.assertEqual(accepted["same_backing_partial"], {"status": "passed", "observed": True})
        trace = "\n".join((line(0, "start", 0, 0, 0, 0, 0, 0, 0),
                           line(1, "overlay-open", 45, 0, 2, 3, 3, 0, 0),
                           line(2, "overlay-close", 60, 0, 5, 6, 6, 0, 0)))
        self.assertEqual(evidence(trace, "bochs", PATCH, GEOMETRY)["logical_pixels"], 0)

    def test_guest_present_timing_preserves_phase_boundaries_and_old_receipts(self):
        old = evidence(virtio(), "virtio", PATCH, GEOMETRY)["guest_present_call_timing"]
        self.assertEqual(old["recorded_window"], {"status": "unmeasured", "accepted_calls": 8})
        accepted = evidence(timed(virtio()), "virtio", PATCH, GEOMETRY)
        self.assertEqual(accepted["qualification"], "passed")
        timing = accepted["guest_present_call_timing"]
        self.assertEqual(timing["overlay"], {
            "status": "measured", "accepted_calls": 2, "measured_calls": 2, "measured_elapsed_ns": 20,
        })
        self.assertEqual(timing["cursor_only"], {
            "status": "no-calls", "accepted_calls": 0, "measured_calls": 0, "measured_elapsed_ns": 0,
        })
        self.assertEqual(timing["scroll_submission"], {
            "status": "measured", "accepted_calls": 1, "measured_calls": 1, "measured_elapsed_ns": 10,
        })

    def test_legacy_bytes_distinguish_repack_attempt_and_accepted_payload(self):
        previous = evidence(timed(virtio()), "virtio", PATCH, GEOMETRY)["guest_legacy_present_copy"]
        self.assertEqual(previous["recorded_window"], {"status": "unmeasured"})

        # First overlay frame makes one failed legacy call and one successful
        # non-repacked legacy call. Other phases issue no legacy calls.
        rows = timed(virtio()).splitlines()
        for i, row in enumerate(rows):
            if any(f"seq={n} " in row for n in range(3, 8)):
                rows[i] = re.sub(r"(?<![a-z_])presents=([0-9]+)", lambda m: f"presents={int(m[1]) + 1}", row)
        trace = with_legacy("\n".join(rows), iter([(0, 0, 0)] * 3 + [(32, 112, 80)] * 5))
        observed = evidence(trace, "virtio", PATCH, GEOMETRY)["guest_legacy_present_copy"]
        self.assertEqual(observed["overlay"], {
            "status": "measured", "compositor_repack_copy_bytes": 32,
            "legacy_requested_payload_bytes": 112, "legacy_accepted_requested_payload_bytes": 80,
        })
        for phase in ("cursor_only", "scroll_submission"):
            self.assertEqual(observed[phase], {
                "status": "measured", "compositor_repack_copy_bytes": 0,
                "legacy_requested_payload_bytes": 0, "legacy_accepted_requested_payload_bytes": 0,
            })

    def test_instrumented_bochs_overlay_requires_a_positive_accepted_legacy_payload(self):
        trace = timed("\n".join((line(0, "start", 0, 0, 0, 0, 0, 0, 0),
                                 line(1, "overlay-open", 1, 0, 0, 0, 0, 0, 0),
                                 line(2, "overlay-close", 2, 0, 1, 1, 1, 0, 0))))
        with self.assertRaisesRegex(ValueError, "without accepted legacy framebuffer payload"):
            evidence(with_legacy(trace, iter([(0, 0, 0)] * 3)), "bochs", PATCH, GEOMETRY, True)
        checked = evidence(with_legacy(trace, iter([(0, 0, 0)] * 2 + [(0, 48, 48)])),
                           "bochs", PATCH, GEOMETRY)
        self.assertEqual(checked["guest_legacy_present_copy"]["overlay"]["legacy_accepted_requested_payload_bytes"], 48)

    def test_legacy_bytes_reject_mixed_monotonic_and_phantom_copies(self):
        fields = " repack_bytes=0 legacy_requested_bytes=0 legacy_accepted_bytes=0"
        trace = with_legacy(timed(virtio()), iter([(0, 0, 0)] * 8))
        for broken, reason in (
            (trace.replace(fields, "", 1), "mixed guest legacy"),
            (trace.replace(fields, fields.replace("repack_bytes=0", "repack_bytes=4"), 1), "nonzero initial"),
            (trace.replace("present_ns=40" + fields, "present_ns=40" + fields.replace("repack_bytes=0", "repack_bytes=4")), "inconsistent guest legacy"),
            (trace.replace("present_ns=40" + fields, "present_ns=40" + fields.replace("legacy_requested_bytes=0", "legacy_requested_bytes=4")), "inconsistent guest legacy"),
            (trace.replace("present_ns=40" + fields, "present_ns=40" + fields.replace("legacy_accepted_bytes=0", "legacy_accepted_bytes=18446744073709551616")), "invalid guest legacy"),
        ):
            with self.subTest(reason=reason), self.assertRaisesRegex(ValueError, reason):
                parse(broken, GEOMETRY)
        backwards = with_legacy(timed(virtio()), iter([(0, 0, 0), (0, 4, 4)] + [(0, 0, 0)] * 6))
        with self.assertRaisesRegex(ValueError, "inconsistent guest legacy"):
            parse(backwards, GEOMETRY)
        # A purely direct submission cannot claim even 4 bytes of accepted
        # legacy payload despite an increased overall accepted-call count.
        scoped = with_legacy(timed(virtio()), iter([(0, 0, 0)] * 6 + [(0, 4, 4)] * 2))
        with self.assertRaisesRegex(ValueError, "inconsistent guest legacy"):
            parse(scoped, GEOMETRY)

    def test_missing_successful_timing_is_incomplete_not_a_zero_cost_call(self):
        accepted = evidence(timed(virtio(), missed_at=4), "virtio", PATCH, GEOMETRY)
        self.assertEqual(accepted["qualification"], "passed")
        self.assertEqual(accepted["guest_present_call_timing"]["overlay"], {
            "status": "incomplete", "accepted_calls": 2, "measured_calls": 1, "measured_elapsed_ns": 10,
        })

    def test_timing_parser_rejects_mixed_and_impossible_samples(self):
        trace = timed(virtio())
        for broken, reason in (
            (trace.replace(" timed_presents=5 present_ns=50", "", 1), "mixed scanout timing"),
            (trace.replace("present_ns=40", "present_ns=20", 1), "inconsistent scanout timing"),
            (trace.replace("timed_presents=4 present_ns=40", "timed_presents=5 present_ns=40", 1),
             "inconsistent scanout timing"),
            (trace.replace("timed_presents=4 present_ns=40", "timed_presents=3 present_ns=40", 1),
             "inconsistent scanout timing"),
            (trace.replace("timed_presents=0 present_ns=0", "timed_presents=0 present_ns=1", 1),
             "nonzero initial scanout timing"),
        ):
            with self.subTest(reason=reason), self.assertRaisesRegex(ValueError, reason):
                parse(broken, GEOMETRY)

    def test_work_is_not_inferred_from_unchanged_pixels_or_no_client_draw(self):
        lines = virtio().splitlines()
        for i in range(3, 9):
            lines[i] = re.sub(r"paints=([0-9]+)", lambda m: f"paints={int(m[1]) + 1}", lines[i])
        trace = "\n".join(lines)
        with self.assertRaisesRegex(ValueError, "hardware-only motion"):
            evidence(trace, "virtio", PATCH, GEOMETRY)
        result = evidence(trace, "virtio", PATCH, GEOMETRY, characterize=True)
        self.assertEqual(result["cursor_only"]["paints"], 1)
        self.assertEqual(result["qualification"], "open")

    def test_missing_duplicate_contamination_and_bad_area_do_not_qualify(self):
        trace = virtio()
        for broken in ("", trace.replace("seq=2 ", "seq=1 "),
                       trace.replace("logical_pixels=4163200", "logical_pixels=4163201"),
                       trace.replace("event=promote", "event=overflow", 1),
                       trace + "\n[SCANOUT-WORK] malformed"):
            with self.subTest(broken=broken[:30]), self.assertRaises(ValueError):
                parse(broken, GEOMETRY)

    def test_repromotion_and_rectangle_are_separate_gates(self):
        trace = "\n".join(virtio().splitlines()[:6] + [RESTORED])
        with self.assertRaisesRegex(ValueError, "re-promote"):
            evidence(trace, "virtio", PATCH, GEOMETRY)
        measured = evidence(trace, "virtio", PATCH, GEOMETRY, characterize=True)
        self.assertEqual(measured["qualification"], "open")
        self.assertEqual(measured["cursor_only"]["cursor"], 17)
        trace = virtio().replace("rect=800,400,160,100", "rect=799,400,160,100")
        with self.assertRaisesRegex(ValueError, "expected partial rectangle"):
            evidence(trace, "virtio", PATCH, GEOMETRY)

    def test_normal_rotated_scroll_passes_only_its_observed_branch(self):
        accepted = evidence(virtio("replaced", True), "virtio", PATCH, GEOMETRY)
        self.assertEqual(accepted["qualification"], "passed")
        self.assertEqual(accepted["cursor_only"]["paints"], 0)
        self.assertEqual(accepted["logical_pixels"], 3 * FULL)
        self.assertEqual(accepted["scroll_rectangle"], (0, 0, *GEOMETRY))
        self.assertEqual(accepted["scroll_backing"], "replaced")
        self.assertTrue(accepted["scroll_full"])
        self.assertEqual(accepted["same_backing_partial"]["status"], "open")
        self.assertFalse(accepted["same_backing_partial"]["observed"])

    def test_mismatched_backing_and_rectangle_cannot_pass_strict_or_close_characterization(self):
        for backing, full, message in (
            ("replaced", False, "replacement scroll backing did not receive a full transfer"),
            ("same", True, "retained scroll backing did not receive exactly the expected partial rectangle"),
        ):
            trace = virtio(backing, full)
            with self.subTest(backing=backing), self.assertRaisesRegex(ValueError, message):
                evidence(trace, "virtio", PATCH, GEOMETRY)
            measured = evidence(trace, "virtio", PATCH, GEOMETRY, characterize=True)
            self.assertEqual(measured["scroll_backing"], backing)
            self.assertEqual(measured["scroll_full"], full)
            self.assertEqual(measured["qualification"], "open")
            self.assertFalse(measured["same_backing_partial"]["observed"])
            self.assertIn(message, measured["open"])

    def test_missing_unknown_or_phase_inconsistent_backing_is_malformed(self):
        for trace in (
            virtio().replace(" backing=same", ""),
            virtio().replace("backing=same", "backing=unknown"),
            virtio().replace("backing=same", "backing=initial"),
            virtio().replace("backing=initial", "backing=replaced", 1),
        ):
            with self.subTest(trace=trace), self.assertRaisesRegex(
                ValueError, "malformed scanout work|invalid .*scanout .*",
            ):
                evidence(trace, "virtio", PATCH, GEOMETRY, characterize=True)

    def test_direct_transfer_requires_current_promotion_without_overlay(self):
        trace = virtio()
        full_rect = " rect=0,0,1920,1080 full=1 backing=replaced"
        for impossible in (
            trace.replace("event=promote frames=12", "event=direct-present frames=12"),
            trace.replace("event=promote frames=62", "event=direct-present frames=62"),
            trace + "\n" + line(8, "direct-present", 76, 18, 5, 9, 9, 4,
                                  3 * FULL + 16000, full_rect),
            "\n".join(trace.splitlines()[:4] + [
                line(3, "direct-present", 46, 18, 3, 4, 4, 2, 2 * FULL, full_rect)]),
        ):
            with self.subTest(impossible=impossible.splitlines()[-1]), self.assertRaisesRegex(
                ValueError, "outside active scanout",
            ):
                parse(impossible, GEOMETRY)

    def test_bochs_cannot_characterize_hardware_or_direct_transfer(self):
        with self.assertRaisesRegex(ValueError, "Bochs reported direct transfer"):
            evidence(virtio(), "bochs", PATCH, GEOMETRY, characterize=True)

    def test_characterization_requires_successful_software_overlay_output(self):
        start = line(0, "start", 0, 0, 0, 0, 0, 0, 0)
        opening = line(1, "overlay-open", 45, 0, 2, 3, 3, 0, 0)
        no_accepted = line(2, "overlay-close", 60, 0, 5, 6, 3, 0, 0)
        no_paint = line(2, "overlay-close", 60, 0, 2, 6, 6, 0, 0)
        ok = line(2, "overlay-close", 60, 0, 5, 6, 6, 0, 0)
        for backend in ("bochs", "virtio"):
            for trace in (start, "\n".join((start, opening)),
                          "\n".join((start, opening, no_accepted)),
                          "\n".join((start, opening, no_paint))):
                with self.subTest(backend=backend, trace=trace), self.assertRaisesRegex(
                    ValueError, "overlay work phase|unfinished scanout transition|did not paint and publish",
                ):
                    evidence(trace, backend, PATCH, GEOMETRY, characterize=True)
        trace = "\n".join((start, opening, ok))
        self.assertEqual(evidence(trace, "virtio", PATCH, GEOMETRY, characterize=True)["qualification"], "open")

    def test_transition_stream_cannot_finish_active_or_double_close(self):
        trace = virtio().splitlines()
        for broken in ("\n".join(trace[:2]),
                       "\n".join(trace[:6] + [line(5, "overlay-close", 61, 18, 4, 5, 5, 1, FULL)])):
            with self.assertRaisesRegex(ValueError, "unfinished scanout transition|invalid scanout overlay"):
                parse(broken, GEOMETRY)

    def test_pinned_qemu_platform_excludes_mixed_nics_or_firmware(self):
        mode = "q35,accel=tcg"
        qemu = ["qemu", "-machine", mode, "-m", "768M", "-smp", "4", "-cdrom", "/local/scene.iso",
                "-nic", "none", "-vga", "none", "-device", "qemu-xhci", "-device", "usb-tablet",
                "-device", "virtio-vga,xres=1920,yres=1080",
                "-drive", "if=pflash,format=raw,unit=0,readonly=on,file=/local/OVMF_CODE.fd",
                "-drive", "if=pflash,format=raw,unit=1,file=/local/OVMF_VARS.fd"]
        guest = dict(qemu_command=qemu, machine=mode, requested_vcpus=4, emulator_vcpus=4,
                     kernel_online_cpus=4, dispatch_cpus=4)
        metadata = dict(guest=guest, tools={"qemu": "QEMU 10.0.13"})
        self.assertEqual(platform(metadata, "[BOOT] firmware=UEFI", "virtio")[0], mode)
        with self.assertRaisesRegex(ValueError, "pinned UEFI"):
            platform(metadata, "[BOOT] firmware=BIOS", "virtio")
        for extra in (["-netdev", "user,id=extra"], ["-net=user"]):
            qemu.extend(extra)
            with self.assertRaisesRegex(ValueError, "no-network"):
                platform(metadata, "[BOOT] firmware=UEFI", "virtio")
            del qemu[-len(extra):]
        qemu[qemu.index("-nic") + 1] = "user"
        with self.assertRaisesRegex(ValueError, "no-network"):
            platform(metadata, "[BOOT] firmware=UEFI", "virtio")

    def test_fixture_witness_must_be_inside_observed_boundaries(self):
        trace = virtio().replace("[STDOUT] " + NO_DRAW + "\n", "")
        trace += "\n" + NO_DRAW
        with self.assertRaisesRegex(ValueError, "outside the measured window"):
            evidence(trace, "virtio", PATCH, GEOMETRY)


if __name__ == "__main__":
    unittest.main()
