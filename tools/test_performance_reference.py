import contextlib
from io import StringIO
import json
from pathlib import Path
from subprocess import CompletedProcess
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import performance_reference as reference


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

    def test_loaded_latency_uses_pooled_events_and_preserves_paired_deltas(self):
        scene = self.scene("desktop-loaded")
        n = reference.EVENTS - reference.WARMUP
        for name, profile, samples in (
            ("boot-01-off", "off", [1_000_000] * n),
            ("boot-01-on", "on", [2_000_000] * n),
            ("boot-02-on", "on", [2_000_000] * (n - 3) + [51_000_000] * 3),
            ("boot-02-off", "off", [3_000_000] * n),
        ):
            scene.boot(name, 4, group=profile)
            folder = scene.folder / name
            folder.mkdir(parents=True)
            (folder / "latency.json").write_text(json.dumps({
                "profiled": profile == "on", "samples": n, "samples_ns": samples,
                "p95_ms": samples[0] / 1e6, "compositor_max_work_ns": 16_900_000 if profile == "on" else None,
            }))
        metrics = reference.scene_metrics(scene)
        self.assertEqual(metrics["profiles"]["on"]["samples"], n * 2)
        self.assertEqual(metrics["profiles"]["on"]["p99_ms"], 51)
        self.assertEqual(metrics["profile_on_minus_off_p95_ms"]["per_pair"], [1, -1])
        gates = reference.gates(scene, self.args, {}, metrics)
        self.assertEqual(gates["status"], "fail")
        self.assertEqual([check["metric"] for check in gates["checks"] if not check["ok"]],
                         ["p99_ms", "compositor_max_work_ms"])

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

    def test_raster_reports_time_per_stage_and_requires_pixel_parity(self):
        scene = self.scene("raster")
        for n in (4, 1):
            scene.boot(f"{n}cpu", n)
        serial = "".join(
            f"[RASTER] lanes={lane} trial={trial} frames=16 sim_ns=100 raster_ns={1000 + trial} "
            "publish_ns=500 frame_done_ns=100 checksum=123 submissions=16\n"
            for trial in range(6) for lane in (1, 2)
        )
        for boot in scene.boots:
            boot.path.mkdir(parents=True)
            (boot.path / "qemu-serial.full.log").write_text(serial)
        metrics = reference.raster_metrics(scene)
        self.assertEqual(metrics["checksum"], 123)
        self.assertEqual(metrics["timings"]["1cpu"]["1lane"]["raster_ns"]["per_trial"], list(range(1001, 1006)))
        (scene.boots[1].path / "qemu-serial.full.log").write_text(serial.replace("checksum=123", "checksum=456"))
        with self.assertRaisesRegex(ValueError, "pixel checksum changed"):
            reference.raster_metrics(scene)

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
