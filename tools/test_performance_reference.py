import contextlib
from io import StringIO
import json
import os
from pathlib import Path
from subprocess import CompletedProcess, run
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import performance_reference as reference
from dwm_cadence import BINS
from scheduler_gui_profile import (
    PEER_DONE, PEER_FRAMES, PEER_READY, peer_publications, primary_publications, summarize,
)


class PerformanceReference(unittest.TestCase):
    def setUp(self):
        workspace = tempfile.TemporaryDirectory()
        self.addCleanup(workspace.cleanup)
        self.output = Path(workspace.name)
        self.args = SimpleNamespace(
            output=self.output, accel="kvm", host_cpus=(0, 1, 2, 3, 4, 5, 6, 7),
            pin_vcpus=(0, 1, 2, 3), vcpus=4, topologies=(1, 2, 4, 8), boots=2,
            desktop_clients=1,
            scene=None, max_late_work_percent=None, max_long_gap_percent=None,
            max_work_p95_ms=None,
            dwm_apic_mode=None, **{f"{name}_iso": None for name in reference.IMAGE_OPTIONS},
        )

    def scene(self, name, iso=None, profile="full"):
        return reference.Scene(name, self.output / name / "run", iso=iso, profile=profile)

    def metadata(self, scene, boot, image):
        return {
            "image": {"sha256": reference.digest(image), "bytes": image.stat().st_size,
                      "profile": scene.profile},
            "host": {"affinity": list(self.args.host_cpus)},
            "git": {"commit": "synthetic"}, "tools": {"qemu": "synthetic"},
            "guest": {"machine": "q35,accel=kvm", "requested_vcpus": boot.cpus,
                      "emulator_vcpus": boot.cpus, "kernel_online_cpus": boot.cpus,
                      "dispatch_cpus": boot.dispatch, "vcpu_host_cpus": list(boot.pins)},
            "result": {"ok": True, "reason": "ok", "missing": [], "forbidden": []},
            "clock": {"guest_source": "hpet"}, "measurements": {"launch_to_ready_wall_ms": 12},
        }

    def record_boot(self, boot, data):
        boot.path.mkdir(parents=True, exist_ok=True)
        (boot.path / "metadata.json").write_text(json.dumps(data))
        (boot.path / "qemu-serial.full.log").write_text("ready\n")
        (boot.path / "qemu-stderr.log").touch()

    def test_default_plan_reuses_terminal_and_pairs_loaded_profiling(self):
        plan = {scene.name: scene for scene in reference.make_plan(self.args)}
        self.assertEqual(len(plan), 14)
        self.assertEqual(len(plan["cpu-dispatch"].boots), 8)
        self.assertIn("pit", plan["cpu-production"].commands[0])
        self.assertTrue(all(boot.dispatch == 1 for boot in plan["cpu-parked"].boots))
        self.assertEqual(plan["deadline-x2apic"].iso, self.output / "images/cpu-dispatch.iso")
        self.assertEqual(plan["gpu-scanout"].iso, plan["storage-ahci"].iso)
        self.assertEqual([boot.group for boot in plan["desktop-loaded"].boots], ["off", "on", "on", "off"])
        loaded = plan["desktop-loaded"].commands
        self.assertNotIn("--iso", loaded[0])
        self.assertTrue(all(str(reference.SHARED_ISO) in argv for argv in loaded[1:]))

    def test_filtered_storage_builds_a_terminal_fixture_only_when_needed(self):
        self.args.scene = ["storage-ahci"]
        self.assertEqual([scene.name for scene in reference.make_plan(self.args)], ["terminal-image", "storage-ahci"])
        self.args.terminal_iso = self.output / "existing.iso"
        self.assertEqual([scene.name for scene in reference.make_plan(self.args)], ["storage-ahci"])

    def test_input_is_copied_once_before_builds_can_replace_its_source(self):
        source = self.output / "current.iso"
        source.write_bytes(b"first image")
        self.args.terminal_iso = self.args.dwm_iso = source
        self.args.scene = ["gpu-scanout", "dwm-1080"]
        inputs = reference.image_inputs(self.args)
        plan = reference.make_plan(self.args)
        pinned, evidence = reference.pin_inputs(plan, inputs, self.output)
        copy = self.args.terminal_iso
        self.assertEqual(len(pinned), 1)
        self.assertEqual(evidence[0]["source_path"], str(source))
        source.write_bytes(b"new build")
        self.assertEqual(copy.read_bytes(), b"first image")
        self.assertEqual(pinned[copy]["sha256"], reference.digest(copy))

    def test_verifier_detects_mixed_source_boots_and_stale_iso(self):
        scene = self.scene("sample", self.output / "input.iso")
        scene.iso.write_bytes(b"sample image")
        scene.boot("boot-01", 4, pins=self.args.pin_vcpus, group="fixed")
        scene.boot("boot-02", 4, pins=self.args.pin_vcpus, group="fixed")
        for boot in scene.boots:
            data = self.metadata(scene, boot, scene.iso)
            self.record_boot(boot, data)
        pinned = {scene.iso: reference.artifact(scene.iso, self.output)}
        evidence, identity = reference.verify_scene(scene, self.args, {}, None, pinned)
        self.assertEqual(evidence["boot_ready_ms"]["fixed"]["per_boot"], [12, 12])
        self.assertEqual(identity["git"]["commit"], "synthetic")
        data["git"]["commit"] = "different"
        self.record_boot(scene.boots[1], data)
        with self.assertRaisesRegex(ValueError, "source, host or QEMU changed"):
            reference.verify_scene(scene, self.args, {}, None, pinned)
        scene.iso.write_bytes(b"unexpected image")
        with self.assertRaisesRegex(ValueError, "pinned ISO changed"):
            reference.verify_scene(scene, self.args, {}, None, pinned)

    def test_marker_or_pin_mismatch_fails_verification(self):
        scene = self.scene("sample", self.output / "input.iso")
        scene.iso.write_bytes(b"sample image")
        scene.boot("boot-01", 4, pins=self.args.pin_vcpus)
        boot = scene.boots[0]
        data = self.metadata(scene, boot, scene.iso)
        data["guest"]["vcpu_host_cpus"] = [3, 2, 1, 0]
        with self.assertRaisesRegex(ValueError, "vCPU affinity mismatch"):
            reference.check_boot(boot, data, self.args, data["image"])
        data["result"]["missing"] = ["fixture checksum marker"]
        with self.assertRaisesRegex(ValueError, "guest marker contract failed"):
            reference.check_boot(boot, data, self.args, data["image"])

    def test_scaling_budget_requires_four_distinct_host_cores(self):
        scene = self.scene("cpu-dispatch")
        scene.folder.mkdir(parents=True)
        (scene.folder / "summary.json").write_text('{"2": {"speedup": 1.6}, "4": {"speedup": 2.4}}')
        topology = {i: {"siblings": f"{i},{i + 6}"} for i in range(4)}
        checks = reference.gates(scene, self.args, topology, None)
        self.assertEqual(checks["status"], "fail")
        self.assertEqual([check["ok"] for check in checks["checks"]], [True, False])
        topology[3] = topology[0]
        self.assertEqual(reference.gates(scene, self.args, topology, None)["status"], "unavailable")

    @staticmethod
    def loaded_serial(with_peer):
        lines = [PEER_READY, "[OP5-GUI-PEER] published=001"] if with_peer else []
        peer_points = {6 + 4 * index: frames
                       for index, frames in enumerate(range(8, PEER_FRAMES + 1, 8))}
        for key in range(1, reference.EVENTS + 1):
            lines.append(f"[OP5-GUI] published={key:03}")
            if with_peer and key in peer_points:
                lines.append(f"[OP5-GUI-PEER] published={peer_points[key]:03}")
        if with_peer:
            lines.append(PEER_DONE)
        return "\n".join(lines) + "\n"

    @staticmethod
    def loaded_work(work_ns=8_000_000):
        work = [0] * BINS
        work[min((work_ns + 999_999) // 1_000_000, BINS - 1)] = 128
        work_bins = ",".join(map(str, work))
        gap_bins = ",".join(["0"] * BINS)
        return (
            f"[PERF-SERVER] seq=0 frames=128 keys=125 pointer=0 lost=0 present_pixels=0 "
            f"clock_failures=0 max_work_ms={work_ns // 1_000_000}\n"
            f"[PERF-CADENCE] seq=0 frames=128 presented=0 work_late={128 if work_ns > 16_000_000 else 0} "
            f"gaps_over_two_periods=0 work_max_ns={work_ns} gap_max_ns=0 "
            f"work_bins={work_bins} gap_bins={gap_bins}\n"
        )

    def record_loaded(self, scene, name, profile, samples, *, peer=True, work_ns=8_000_000):
        scene.boot(name, 4, group=profile)
        folder = scene.folder / name
        folder.mkdir(parents=True)
        serial = self.loaded_serial(peer)
        if profile == "on":
            serial += self.loaded_work(work_ns)
        timing = [1_000_000] * reference.WARMUP + samples
        (folder / "run.log").write_text("".join(
            "[INPUT-TIMING] " + json.dumps({"phase": f"key-{index:03}", "wall_ns": ns}) + "\n"
            for index, ns in enumerate(timing, 1)))
        row = {
            "profiled": profile == "on", "samples": len(samples), "samples_ns": samples,
            "p95_ms": -1,  # Deliberately stale; the reference must use raw samples.
            "compositor_max_work_ns": work_ns if profile == "on" else None,
        }
        if peer:
            row["peer"] = peer_publications(serial, primary_publications(serial))
        (folder / "qemu-serial.full.log").write_text(serial)
        (folder / "latency.json").write_text(json.dumps(row))
        return folder

    def test_loaded_latency_uses_pooled_events_and_preserves_paired_deltas(self):
        scene = self.scene("desktop-loaded")
        self.args.desktop_clients = 2
        n = reference.EVENTS - reference.WARMUP
        for name, profile, samples in (
            ("boot-01-off", "off", [1_000_000] * n),
            ("boot-01-on", "on", [2_000_000] * n),
            ("boot-02-on", "on", [2_000_000] * (n - 3) + [51_000_000] * 3),
            ("boot-02-off", "off", [3_000_000] * n),
        ):
            self.record_loaded(scene, name, profile, samples, work_ns=16_900_000)
        metrics = reference.scene_metrics(scene, desktop_clients=2)
        self.assertEqual(metrics["profiles"]["on"]["samples"], n * 2)
        self.assertEqual(metrics["profiles"]["on"]["p99_ms"], 51)
        self.assertEqual(metrics["profile_on_minus_off_p95_ms"]["per_pair"], [1, -1])
        self.assertEqual(metrics["verified_peer_boots"], 4)
        gates = reference.gates(scene, self.args, {}, metrics)
        self.assertEqual(gates["status"], "fail")
        self.assertEqual([check["metric"] for check in gates["checks"] if not check["ok"]],
                         ["p99_ms", "compositor_max_work_ms"])

    def test_fast_single_client_cannot_pass_two_client_budget(self):
        scene = self.scene("desktop-loaded")
        n = reference.EVENTS - reference.WARMUP
        for mode in ("off", "on"):
            self.record_loaded(scene, f"boot-{mode}", mode, [1_000_000] * n, peer=False)
        metrics = reference.scene_metrics(scene, desktop_clients=1)
        self.assertEqual(metrics["profiles"]["on"]["p95_ms"], 1)
        self.assertEqual(metrics["verified_peer_boots"], 0)
        self.assertEqual(reference.gates(scene, self.args, {}, metrics)["status"], "unavailable")
        self.args.desktop_clients = 2
        self.assertEqual(reference.gates(scene, self.args, {}, metrics)["status"], "unavailable")
        with self.assertRaisesRegex(ValueError, "peer frame progress"):
            reference.scene_metrics(scene, desktop_clients=2)

    def test_two_witnessed_clients_can_pass_the_existing_limits(self):
        scene = self.scene("desktop-loaded")
        self.args.desktop_clients = 2
        n = reference.EVENTS - reference.WARMUP
        for mode in ("off", "on"):
            self.record_loaded(scene, f"boot-{mode}", mode, [25_000_000] * n)
        metrics = reference.scene_metrics(scene, desktop_clients=2)
        gate = reference.gates(scene, self.args, {}, metrics)
        self.assertEqual(gate["status"], "pass")
        self.assertEqual({check["metric"]: check["maximum"] for check in gate["checks"]},
                         reference.LATENCY_TARGETS)

    def test_saved_peer_evidence_must_match_raw_concurrent_progress(self):
        scene = self.scene("desktop-loaded")
        n = reference.EVENTS - reference.WARMUP
        self.record_loaded(scene, "boot-off", "off", [1_000_000] * n)
        folder = self.record_loaded(scene, "boot-on", "on", [1_000_000] * n)
        row_path = folder / "latency.json"
        row = json.loads(row_path.read_text())
        row["peer"]["checkpoints"].pop()
        row_path.write_text(json.dumps(row))
        with self.assertRaisesRegex(ValueError, "stored peer progress"):
            reference.scene_metrics(scene, desktop_clients=2)
        (folder / "qemu-serial.full.log").write_text(self.loaded_serial(False) + self.loaded_work())
        with self.assertRaisesRegex(ValueError, "peer frame progress"):
            reference.scene_metrics(scene, desktop_clients=2)

    def test_all_peer_frames_before_measured_inputs_do_not_prove_concurrency(self):
        scene = self.scene("desktop-loaded")
        n = reference.EVENTS - reference.WARMUP
        self.record_loaded(scene, "boot-off", "off", [1_000_000] * n)
        folder = self.record_loaded(scene, "boot-on", "on", [1_000_000] * n)
        serial = [
            PEER_READY,
            "[OP5-GUI-PEER] published=001",
            *(f"[OP5-GUI-PEER] published={k:03}" for k in range(8, PEER_FRAMES + 1, 8)),
            self.loaded_serial(False),
            PEER_DONE,
        ]
        (folder / "qemu-serial.full.log").write_text("\n".join(serial) + "\n" + self.loaded_work())
        with self.assertRaisesRegex(ValueError, "throughout the measured inputs"):
            reference.scene_metrics(scene, desktop_clients=2)

    def test_profiled_compositor_work_cannot_be_zero_or_absent(self):
        scene = self.scene("desktop-loaded")
        n = reference.EVENTS - reference.WARMUP
        self.record_loaded(scene, "boot-off", "off", [1_000_000] * n)
        folder = self.record_loaded(scene, "boot-on", "on", [1_000_000] * n, work_ns=0)
        row_path = folder / "latency.json"
        with self.assertRaisesRegex(ValueError, "profiled compositor work"):
            reference.scene_metrics(scene, desktop_clients=2)
        row = json.loads(row_path.read_text())
        row["compositor_max_work_ns"] = None
        row_path.write_text(json.dumps(row))
        with self.assertRaisesRegex(ValueError, "profiled compositor work"):
            reference.scene_metrics(scene, desktop_clients=2)

    def test_saved_loaded_samples_and_work_must_match_raw_records(self):
        scene = self.scene("desktop-loaded")
        n = reference.EVENTS - reference.WARMUP
        self.record_loaded(scene, "boot-off", "off", [25_000_000] * n)
        on = self.record_loaded(scene, "boot-on", "on", [51_000_000] * n, work_ns=23_000_000)
        raw = summarize(on, profiled=True, clients=2)
        self.assertEqual(raw["samples_ns"], [51_000_000] * n)
        self.assertEqual(raw["compositor_max_work_ns"], 23_000_000)
        output = on / "latency.json"
        for fields, hint in (({"samples_ns": [1_000_000] * n}, "input timing"),
                             ({"compositor_max_work_ns": 1_000_000}, "compositor work")):
            with self.subTest(hint=hint):
                forged = json.dumps({**raw, **fields})
                output.write_text(forged)
                with self.assertRaisesRegex(ValueError, hint):
                    reference.scene_metrics(scene, desktop_clients=2)
                self.assertEqual(output.read_text(), forged)

    def test_loaded_collector_and_verifier_agree_without_rewriting_reports(self):
        scene = self.scene("desktop-loaded")
        n = reference.EVENTS - reference.WARMUP
        summaries = {}
        for profile in ("off", "on"):
            folder = self.record_loaded(scene, f"boot-{profile}", profile,
                                        list(range(20_000_000, 20_000_000 + n)))
            stored = folder / "latency.json"
            summarize(folder, profiled=profile == "on", clients=2)
            summaries[stored] = stored.read_bytes()
        self.args.desktop_clients = 2
        metrics = reference.scene_metrics(scene, desktop_clients=2)
        self.assertEqual(reference.gates(scene, self.args, {}, metrics)["status"], "pass")
        self.assertEqual(metrics["verified_peer_boots"], 2)
        self.assertTrue(all(path.read_bytes() == data for path, data in summaries.items()))

    def test_missing_or_wrong_raw_event_records_cannot_qualify(self):
        scene = self.scene("desktop-loaded")
        n = reference.EVENTS - reference.WARMUP
        off = self.record_loaded(scene, "boot-off", "off", [25_000_000] * n)
        self.record_loaded(scene, "boot-on", "on", [25_000_000] * n)
        timing = off / "run.log"
        original = timing.read_text()
        for broken, hint in ((original.replace('"key-125"', '"key-124"'), "timing markers"),
                             (original.replace('25000000', 'true', 1), "wall time")):
            with self.subTest(hint=hint):
                timing.write_text(broken)
                with self.assertRaisesRegex(ValueError, hint):
                    reference.scene_metrics(scene, desktop_clients=2)
        timing.unlink()
        with self.assertRaises(FileNotFoundError):
            reference.scene_metrics(scene, desktop_clients=2)

    def test_dwm_p95_gate_checks_each_boot_and_bounds_overflow_bucket(self):
        scene = self.scene("dwm-1440")
        self.args.max_work_p95_ms = 21
        scene.boot("boot-01", 4)
        scene.boot("boot-02", 4)
        for boot, p95, maximum in zip(scene.boots, (20, None), (23_000_000, 70_100_000), strict=True):
            boot.path.mkdir(parents=True)
            (boot.path / "result.json").write_text(json.dumps({"drag": {
                "late_work_percent": 99,
                "long_gap_percent": 0,
                "work": {"p95_upper_ms": p95, "max_ns": maximum},
            }}))
        metrics = reference.scene_metrics(scene)
        self.assertEqual(metrics["work_p95_upper_ms"]["per_boot"], [20, 71])
        self.assertEqual(reference.gates(scene, self.args, {}, metrics)["status"], "fail")

    def test_raster_production_source_reproduces_golden_on_host(self):
        src = Path(__file__).with_name("test_sdk_raster_scene_host.rs")
        binary = self.output / "raster-scene-oracle"
        run([os.environ.get("RUSTC", "rustc"), "--edition=2021", "--test",
             "-Dwarnings", "-O", str(src), "-o", str(binary)], check=True)
        run([str(binary)], check=True, timeout=30)

    def raster_scene(self, *, checksum=reference.RASTER_FIXED_CHECKSUM, parallel_frames=16,
                     report_workers=True):
        scene = self.scene("raster")
        for n in (4, 1):
            scene.boot(f"{n}cpu", n)
        serial = ""
        for trial in range(6):
            for lane in (1, 2):
                worker_field = f" worker_frames={parallel_frames if lane == 2 else 0}" if report_workers else ""
                serial += (
                    f"[RASTER] lanes={lane} trial={trial} frames=16 sim_ns=100 raster_ns={1000 + trial} "
                    f"publish_ns=500 frame_done_ns=100 checksum={checksum} submissions=16{worker_field}\n"
                )
        for boot in scene.boots:
            boot.path.mkdir(parents=True)
            (boot.path / "qemu-serial.full.log").write_text(serial)
        return scene

    def test_raster_reports_time_per_stage_and_actual_worker_frames(self):
        scene = self.raster_scene()
        metrics = reference.raster_metrics(scene)
        self.assertEqual(metrics["checksum"], reference.RASTER_FIXED_CHECKSUM)
        self.assertEqual(metrics["worker_frames_per_trial"], {"1lane": 0, "2lane": 16})
        self.assertEqual(metrics["timings"]["1cpu"]["1lane"]["raster_ns"]["per_trial"], list(range(1001, 1006)))

    def test_raster_agreement_on_wrong_pixels_fails_even_for_all_boots(self):
        scene = self.raster_scene(checksum=123)
        with self.assertRaisesRegex(ValueError, "fixed scene checksum mismatch"):
            reference.raster_metrics(scene)

    def test_raster_serial_work_cannot_pass_as_parallel(self):
        scene = self.raster_scene(parallel_frames=0)
        with self.assertRaisesRegex(ValueError, "raster worker completions"):
            reference.raster_metrics(scene)

    def test_older_raster_records_are_missing_new_worker_evidence(self):
        scene = self.raster_scene(report_workers=False)
        with self.assertRaisesRegex(ValueError, "missing or duplicate raster trials"):
            reference.raster_metrics(scene)

    def run_selected_loaded(self, *, clients, elapsed_ns, fail_last=False):
        source = self.output / "source.iso"
        source.write_bytes(b"pinned input")
        image = self.output / "images/input.iso"
        scene = self.scene("desktop-loaded", image, "dwm")
        scene.call("example-loaded-wrapper.py")
        self.args.desktop_clients = clients
        plan = [scene]
        if fail_last:
            failing = self.scene("failing-wrapper", image, "dwm")
            failing.call("example-failing-wrapper.py")
            plan.append(failing)

        def simulate_wrapper(argv, **kwargs):
            if str(argv[-1]).endswith("example-failing-wrapper.py"):
                return CompletedProcess(argv, 17)
            n = reference.EVENTS - reference.WARMUP
            for profile in ("off", "on"):
                folder = self.record_loaded(scene, f"boot-{profile}", profile,
                                            [elapsed_ns] * n, peer=clients == 2)
                boot = scene.boots[-1]
                serial_path = folder / "qemu-serial.full.log"
                serial = serial_path.read_text()
                self.record_boot(boot, self.metadata(scene, boot, image))
                serial_path.write_text(serial)
            return CompletedProcess(argv, 0)

        output = StringIO()
        with patch.object(reference.subprocess, "run", side_effect=simulate_wrapper), \
                contextlib.redirect_stdout(output), contextlib.redirect_stderr(StringIO()):
            result = reference.run(plan, {image: source}, self.args, {})
        return result, reference.load_json(self.output / "reference.json"), output.getvalue()

    def test_characterization_retained_without_claiming_kvm_budget(self):
        code, manifest, output = self.run_selected_loaded(clients=1, elapsed_ns=1_000_000)
        row, = manifest["scenes"]
        self.assertEqual((code, manifest["status"], row["status"]), (2, "incomplete", "incomplete"))
        self.assertIn("[PERFORMANCE-REFERENCE] incomplete:", output)
        self.assertEqual(row["numeric_gates"]["status"], "unavailable")
        self.assertIn("two verified", row["numeric_gates"]["reason"])
        self.assertEqual(row["metrics"]["profiles"]["off"]["p95_ms"], 1)
        self.assertEqual(len(row["boots"]), 2)
        self.assertTrue(any(artifact["path"].endswith("latency.json") for artifact in row["artifacts"]))

    def test_valid_selected_two_client_kvm_budget_passes(self):
        code, manifest, _ = self.run_selected_loaded(clients=2, elapsed_ns=25_000_000)
        row, = manifest["scenes"]
        self.assertEqual((code, manifest["status"], row["status"]), (0, "pass", "pass"))
        self.assertEqual(manifest["plan"], ["desktop-loaded"])
        self.assertEqual(row["numeric_gates"]["status"], "pass")
        self.assertEqual(row["metrics"]["verified_peer_boots"], 2)

    def test_actual_numeric_failure_is_not_incomplete(self):
        code, manifest, _ = self.run_selected_loaded(clients=2, elapsed_ns=51_000_000)
        row, = manifest["scenes"]
        self.assertEqual((code, manifest["status"], row["status"]), (1, "fail", "fail"))
        self.assertEqual(row["numeric_gates"]["status"], "fail")
        self.assertEqual(row["error"], "numeric budget exceeded")

    def test_actual_failure_takes_precedence_over_a_missing_budget(self):
        code, manifest, _ = self.run_selected_loaded(clients=1, elapsed_ns=1_000_000, fail_last=True)
        incomplete, failed = manifest["scenes"]
        self.assertEqual((code, manifest["status"], incomplete["status"], failed["status"]),
                         (1, "fail", "incomplete", "fail"))

    def test_kvm_drag_needs_resolution_gate_pair_and_tcg_correctness_does_not(self):
        metrics = {"late_work_percent": {"max": 30}, "long_gap_percent": {"max": 1},
                   "work_p95_upper_ms": {"max": 20}}
        for name, work_option, limit in (
                ("dwm-1080", "max_late_work_percent", 40),
                ("dwm-1440", "max_work_p95_ms", 21)):
            with self.subTest(scene=name):
                scene = self.scene(name)
                self.args.max_late_work_percent = self.args.max_long_gap_percent = self.args.max_work_p95_ms = None
                result = reference.gates(scene, self.args, {}, metrics)
                self.assertEqual(result["status"], "unavailable")
                self.assertIn("--max-long-gap-percent", result["reason"])
                self.assertIn(f"--{work_option.replace('_', '-')}", result["reason"])
                setattr(self.args, work_option, limit)
                self.assertEqual(reference.gates(scene, self.args, {}, metrics)["status"], "unavailable")
                self.args.max_long_gap_percent = 2
                self.assertEqual(reference.gates(scene, self.args, {}, metrics)["status"], "pass")
                setattr(self.args, work_option, None)
                self.args.max_long_gap_percent = 0
                self.assertEqual(reference.gates(scene, self.args, {}, metrics)["status"], "fail")
        self.args.max_long_gap_percent = None
        self.args.accel = "tcg"
        self.assertIsNone(reference.gates(self.scene("dwm-1080"), self.args, {}, metrics))
        self.assertIsNone(reference.gates(self.scene("cpu-dispatch"), self.args, {}, None))

    def test_manifest_retains_failed_wrapper_log_and_runs_next_scene(self):
        source = self.output / "source.iso"
        source.write_bytes(b"pinned input")
        image = self.output / "images/input.iso"
        failure = self.scene("failure", image)
        failure.call("example-failure.py")
        success = self.scene("success", image)
        success.call("example-success.py")
        success.boot(".", 4)

        def simulate_wrapper(argv, **kwargs):
            if str(argv[-1]).endswith("example-failure.py"):
                kwargs["stdout"].write(b"fixture failed\n")
                return CompletedProcess(argv, 17)
            self.record_boot(success.boots[0], self.metadata(success, success.boots[0], image))
            return CompletedProcess(argv, 0)

        with patch.object(reference.subprocess, "run", side_effect=simulate_wrapper), \
                contextlib.redirect_stdout(StringIO()), contextlib.redirect_stderr(StringIO()):
            result = reference.run([failure, success], {image: source}, self.args, {})
        self.assertEqual(result, 1)
        manifest = reference.load_json(self.output / "reference.json")
        bad, good = manifest["scenes"]
        self.assertEqual((manifest["status"], bad["status"], good["status"]), ("fail", "fail", "pass"))
        path = self.output / bad["commands"][0]["log"]
        self.assertEqual(bad["artifacts"][0]["sha256"], reference.digest(path))
        self.assertEqual(manifest["input_images"][0]["sha256"], good["image"]["sha256"])


if __name__ == "__main__":
    unittest.main()
