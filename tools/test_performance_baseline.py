import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import performance_baseline as baseline
import performance_metadata as metadata


class Contracts(unittest.TestCase):
    def test_extension_retains_the_complete_existing_correctness_budget(self):
        original = json.loads(
            (baseline.ROOT / "tools/sdk_latency_markers.json").read_text()
        )
        expanded = baseline.contract()
        for key in ("required", "forbidden"):
            for item in original[key]:
                self.assertIn(item, expanded[key])
        actions = expanded["run"]["command_actions"]["exec /app/gui_server"]
        labels = [v["measure_start"] for v in actions if "measure_start" in v]
        self.assertEqual(len(labels), 25)
        self.assertEqual(len(set(labels)), 25)
        self.assertIn("wheel-burst", labels)
        for case in ("short", "long", "drag"):
            self.assertTrue(all(f"{case}-{i}" in labels for i in range(1, 7)))

    def test_small_sample_tails_are_explicitly_not_a_latency_sla(self):
        s = baseline.stats([5, 1, 2, 3, 4])
        self.assertEqual((s["p50"], s["p95"], s["p99"]), (3, 5, 5))
        self.assertIn("do not establish", s["tails"])

    def test_qemu_count_is_requested_not_guest_online(self):
        for args, n in [
            (["qemu"], 1),
            (["qemu", "-smp", "4"], 4),
            (["qemu", "-smp=cpus=8,sockets=2"], 8),
        ]:
            self.assertEqual(metadata.cpu_count(args), n)

    def test_scheduler_entry_supersedes_ap_bringup(self):
        boot = "[SMP] hardware_online=4 scheduler=up dispatch_cpus=1 APs=parked\n"
        self.assertEqual(metadata.guest_cpu_state(""), {})
        self.assertEqual(metadata.guest_cpu_state(boot), {
            "kernel_online_cpus": 4, "kernel_scheduler": "up", "dispatch_cpus": 1,
        })
        apic = "[SMP] apic_mode=x2apic-msr\r\n"
        self.assertEqual(metadata.guest_cpu_state(apic + boot + "[SMP-DISPATCH] dispatch_cpus=4\n"), {
            "kernel_online_cpus": 4, "kernel_scheduler": "smp", "dispatch_cpus": 4,
            "apic_mode": "x2apic-msr",
        })

    def test_hash_records_file_content(self):
        with tempfile.TemporaryDirectory() as folder:
            p = Path(folder) / "image"
            p.write_bytes(b"one")
            a = metadata.digest(p)
            p.write_bytes(b"two")
            self.assertNotEqual(a, metadata.digest(p))


class BootSeries(unittest.TestCase):
    def boot(self, root, index, value):
        folder = Path(root) / f"boot-{index:02d}"
        folder.mkdir()
        (folder / "markers.json").write_text("{}")
        machine = "q35,accel=tcg"
        return folder, {
            "metadata": {
                "git": {"commit": "1", "tracked_diff_sha256": "2"},
                "image": {"sha256": "3", "profile": "full"},
                "tools": {"qemu": "version"},
                "host": {"affinity": [0, 1]},
                "clock": {"guest_source": "hpet"},
                "guest": {
                    "machine": machine,
                    "requested_vcpus": 2,
                    "emulator_vcpus": 2,
                    "kernel_online_cpus": 2,
                    "dispatch_cpus": 2,
                    "qemu_command": [
                        "qemu", "-machine", machine, "-smp", "2", "-m", "512M",
                        "-serial", f"file:{folder}/qemu-serial.log",
                        "-qmp", f"unix:{folder}/qmp.sock,server,nowait",
                    ],
                },
                "result": {"ok": True, "missing": [], "forbidden": []},
                "measurements": {"launch_to_ready_wall_ms": value + 100},
            },
            "ui": {
                scene: {"stream_completion_ms": baseline.stats([value] * 5), "warmup": 300}
                for scene in baseline.UI_TRIALS
            } | {"wheel-burst": {"wall_ms": value + 10}},
            "core": {"cpu-1": {"guest_elapsed_ms": baseline.stats([value / 2] * 5)}},
        }

    def test_captures_between_boot_dispersion_without_warmups(self):
        with tempfile.TemporaryDirectory() as root:
            boots = [self.boot(root, i, value) for i, value in enumerate([12, 8, 10], 1)]
            report = baseline.summarize_boots(boots, "tcg", 2)
        self.assertEqual(report["harness_start_to_ready_wall_ms"]["per_boot"], [112, 108, 110])
        self.assertEqual(report["boot_reports"], [f"boot-{i:02d}/baseline.json" for i in range(1, 4)])
        self.assertEqual(report["ui_stream_ms"]["wheel"], {
            "median": 10, "median_absolute_deviation": 2, "min": 8, "max": 12,
            "per_boot": [12, 8, 10],
        })
        self.assertEqual(report["wheel_burst_ms"]["per_boot"], [22, 18, 20])
        self.assertEqual(report["core_elapsed_ms"]["cpu-1"]["per_boot"], [6, 4, 5])

    def test_rejects_mixed_images_and_marker_contracts(self):
        with tempfile.TemporaryDirectory() as root:
            first = self.boot(root, 1, 12)
            second = self.boot(root, 2, 10)
            second[1]["metadata"]["image"]["sha256"] = "4"
            with self.assertRaisesRegex(ValueError, r"reference changed \(image\)"):
                baseline.summarize_boots([first, second], "tcg", 2)
            second[1]["metadata"]["image"]["sha256"] = "3"
            (second[0] / "markers.json").write_text('{"required":["changed"]}')
            with self.assertRaisesRegex(ValueError, r"reference changed \(markers_sha256\)"):
                baseline.summarize_boots([first, second], "tcg", 2)

    def test_rejects_wrong_accelerator_missing_dispatch_and_invalid_timings(self):
        with tempfile.TemporaryDirectory() as root:
            first = self.boot(root, 1, 12)
            second = self.boot(root, 2, 10)
            with self.assertRaisesRegex(ValueError, "accelerator did not match kvm"):
                baseline.summarize_boots([first, second], "kvm", 2)
            second[1]["metadata"]["guest"]["dispatch_cpus"] = 1
            with self.assertRaisesRegex(ValueError, "unexpected vCPU topology"):
                baseline.summarize_boots([first, second], "tcg", 2)
            second[1]["metadata"]["guest"]["dispatch_cpus"] = 2
            second[1]["metadata"]["measurements"]["launch_to_ready_wall_ms"] = None
            with self.assertRaisesRegex(ValueError, "invalid duration"):
                baseline.summarize_boots([first, second], "tcg", 2)

    def test_strict_report_requires_input_frame_evidence(self):
        phases = {
            f"{scene}-{n}": {"commits": 1, "completed_frames": 1}
            for scene, numbers in baseline.UI_TRIALS.items() for n in numbers
        }
        with patch.object(baseline, "parse_phases", return_value=phases):
            with self.assertRaisesRegex(ValueError, "unexpected input scenes"):
                baseline.report("unused", strict=True)
            phases["wheel-burst"] = {"commits": 1, "completed_frames": 0}
            with self.assertRaisesRegex(ValueError, "missing SDK metrics or frame completions"):
                baseline.report("unused", strict=True)

    def test_series_builds_once_and_reuses_image_for_followup_boots(self):
        with tempfile.TemporaryDirectory() as root:
            argv = ["performance_baseline.py", "--output", root, "--boots", "3"]
            with (
                patch.object(baseline.sys, "argv", argv),
                patch.object(baseline, "run_boot") as run_boot,
                patch.object(baseline, "report") as report,
                patch.object(baseline, "summarize_boots", return_value={}),
                patch("builtins.print"),
            ):
                baseline.main()
            self.assertEqual([call.args[2] for call in run_boot.call_args_list], [False, True, True])
            self.assertEqual(
                [call.args[0].name for call in report.call_args_list],
                ["boot-01", "boot-02", "boot-03"],
            )
            self.assertTrue((Path(root) / "series.json").is_file())


if __name__ == "__main__":
    unittest.main()
