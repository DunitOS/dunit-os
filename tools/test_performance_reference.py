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
from check_deadline_archive import CPU_FIELDS
from deadline_bench import APIC_MODES, DEADLINE_STDOUT, EXIT as DEADLINE_EXIT, READY as DEADLINE_READY
from deadline_bench import manifest as deadline_manifest, verify as verify_deadline
from dwm_cadence import BINS, DRAG_OFFSET_X, DRAG_PATCH, RESOLUTIONS, contract as drag_contract, drag_result
from ipc_contention_bench import CASES, LOADED as IPC_LOADED
from ipc_contention_bench import boot_name as ipc_boot_name, boot_result as ipc_boot_result
from ipc_contention_bench import contract as ipc_contract
from ipc_copy_bench import EXIT_MARKER as IPC_EXIT
from scheduler_gui_profile import (
    PEER_DONE, PEER_FRAMES, PEER_READY, peer_publications, primary_publications, summarize,
)
from smp_scaling_bench import ITERATIONS, LANES, TRIALS, manifest as cpu_manifest
from smp_scaling_bench import summarize as summarize_cpu, verify as verify_cpu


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
        metrics = {"2": {"speedup": 1.6}, "4": {"speedup": 2.4}}
        topology = {i: {"siblings": f"{i},{i + 6}"} for i in range(4)}
        checks = reference.gates(scene, self.args, topology, metrics)
        self.assertEqual(checks["status"], "fail")
        self.assertEqual([check["ok"] for check in checks["checks"]], [True, False])
        topology[3] = topology[0]
        self.assertEqual(reference.gates(scene, self.args, topology, metrics)["status"], "unavailable")

    @staticmethod
    def cpu_serial(n, elapsed):
        done = "[SMP-SCALING] all checks passed"
        exit_line = "[EXEC] /tmp/scale returned code=0"
        cleanup = "[PROCESS-RUN] VFS handles clean"
        lines = [marker for marker in dict.fromkeys(cpu_manifest(n, "dispatch")["required"])
                 if marker not in (done, exit_line, cleanup)]
        lines += [f"[SMP] cpu={i} apic={i} ready=1 ipi={n - 1 if i == 0 else 1} timer=2 "
                  f"work={0 if i == 0 else 2147450880 * (i + 1)}" for i in range(n)]
        idle = {"scene": "idle", "trial": 0, "span_ns": 1_005_000_000, "pit": 101,
                "lapic": [0] * n, "worker_chunks": [0] * 4, "overshoot_ns": [500_000]}
        lines.append("[STDOUT] [DEADLINE] " + json.dumps(idle))
        for trial in range(TRIALS):
            for scene, workers in (("fixed", LANES), ("jobs", n)):
                begin = 100_000 * (1 + trial * 2 + (scene == "jobs"))
                duration = (10 * elapsed if trial == 0 else elapsed) if scene == "fixed" else 100
                mid = begin + duration // 2
                end = begin + duration
                lines.append(f"[STDOUT] [SMP-SCALING] scene={scene} trial={trial} workers={workers} "
                             f"work={workers * ITERATIONS} begin={begin} end={end}")
                for lane in range(workers):
                    checksum = ITERATIONS * (2 * lane * ITERATIONS + ITERATIONS - 1 + 255) // 2
                    cpu = lane % n
                    lines.append(f"[STDOUT] [SMP-LANE] lane={lane} sum={checksum} "
                                 f"a={begin},{mid},{cpu},{cpu} b={mid},{end},{cpu},{cpu}")
        lines.extend((done, exit_line, cleanup))
        return "\n".join(lines) + "\n"

    def record_cpu_dispatch(self, *, elapsed_at_four=300):
        iso = self.output / "cpu-input.iso"
        iso.write_bytes(b"synthetic CPU image")
        scene = self.scene("cpu-dispatch", iso)
        results = {}
        for n in self.args.topologies:
            scene.boot(f"{n}cpu-01", n, pins=self.args.host_cpus[:n])
            boot = scene.boots[-1]
            metadata = self.metadata(scene, boot, iso)
            metadata["guest"]["machine"] = f"q35,accel={self.args.accel}"
            metadata["clock"]["guest_resolution_ns"] = 10
            metadata["measurements"]["idle_vcpus"] = {"wall_ns": 5_000_000_000, "vcpus": [
                {"index": i, "host_affinity": [pin], "runtime_ns": int(i == 0)}
                for i, pin in enumerate(boot.pins)]}
            self.record_boot(boot, metadata)
            elapsed = {1: 1200, 2: 600, 4: elapsed_at_four, 8: 200}[n]
            serial = self.cpu_serial(n, elapsed)
            (boot.path / "qemu-serial.full.log").write_text(serial)
            results[n] = [verify_cpu(serial, metadata, n, "dispatch", list(boot.pins), self.args.accel)]
        scene.report("results.json", "summary.json")
        scene.reports[0].write_text(json.dumps(results))
        scene.reports[1].write_text(json.dumps(summarize_cpu(results, self.args.accel, "dispatch")))
        return scene

    def verify_cpu_dispatch(self, scene):
        topology = {i: {"siblings": str(i)} for i in self.args.host_cpus}
        pinned = {scene.iso: reference.artifact(scene.iso, self.output)}
        result, _ = reference.verify_scene(scene, self.args, topology, None, pinned)
        return result

    def test_cpu_dispatch_gates_apply_to_replayed_measurements(self):
        result = self.verify_cpu_dispatch(self.record_cpu_dispatch(elapsed_at_four=600))
        self.assertEqual(result["metrics"]["1"]["fixed_median_ns"], 1200)
        self.assertEqual(result["numeric_gates"]["status"], "fail")
        self.assertEqual([row["speedup"] for row in result["numeric_gates"]["checks"]], [2, 2])

    def test_cpu_dispatch_valid_replay_passes_selected_limits(self):
        result = self.verify_cpu_dispatch(self.record_cpu_dispatch())
        self.assertEqual(result["numeric_gates"]["status"], "pass")
        self.assertEqual(result["metrics"]["4"]["fixed_median_ns"], 300)

    def test_cpu_dispatch_rejects_forged_speedup(self):
        scene = self.record_cpu_dispatch(elapsed_at_four=600)
        summary = reference.load_json(scene.reports[1])
        summary["4"]["speedup"] = 4
        scene.reports[1].write_text(json.dumps(summary))
        with self.assertRaisesRegex(ValueError, "stored CPU summary.json does not match replay"):
            self.verify_cpu_dispatch(scene)

    def test_cpu_dispatch_rejects_forged_trial_and_metadata_type(self):
        scene = self.record_cpu_dispatch()
        original = scene.reports[0].read_text()
        for field in ("trial", "metadata"):
            with self.subTest(field=field):
                result = json.loads(original)
                boot = result["1"][0]
                if field == "trial":
                    boot["trials"][2]["elapsed_ns"] -= 1
                else:
                    boot["metadata"]["result"]["ok"] = 1  # Numerically equal, different JSON type.
                scene.reports[0].write_text(json.dumps(result))
                with self.assertRaisesRegex(ValueError, "stored CPU results.json does not match replay"):
                    self.verify_cpu_dispatch(scene)

    def test_cpu_dispatch_rejects_missing_malformed_duplicate_and_late_trials(self):
        scene = self.record_cpu_dispatch()
        serial = scene.boots[0].path / "qemu-serial.full.log"
        original = serial.read_text()
        rows = original.splitlines(keepends=True)
        index = next(i for i, row in enumerate(rows) if "scene=fixed trial=1 " in row)
        for label, changed in (
                ("missing", rows[:index] + rows[index + 1:]),
                ("duplicate", rows[:index] + [rows[index]] + rows[index:]),
                ("malformed", rows[:index] + ["[STDOUT] [SMP-SCALING] scene=\n"] + rows[index + 1:]),
                ("malformed lane", rows[:index + 1] + ["[STDOUT] [SMP-LANE] malformed\n"] + rows[index + 1:]),
                ("after exit", rows + [rows[index]]),
        ):
            with self.subTest(label=label):
                serial.write_text("".join(changed))
                with self.assertRaisesRegex(ValueError, "invalid raw CPU evidence"):
                    self.verify_cpu_dispatch(scene)

    def test_cpu_dispatch_replays_required_and_phase_scoped_forbidden_markers(self):
        scene = self.record_cpu_dispatch()
        path = scene.boots[0].path / "qemu-serial.full.log"
        original = path.read_text()
        path.write_text("[USER-FAULT] before readiness\n" + original)
        self.assertEqual(self.verify_cpu_dispatch(scene)["numeric_gates"]["status"], "pass")
        for marker in ("[TERM-007] Starting main loop", "[CLOCK] source=hpet",
                       "[SMP-SCALING] all checks passed"):
            with self.subTest(missing=marker):
                path.write_text(original.replace(marker, ""))
                with self.assertRaisesRegex(ValueError, "raw CPU marker contract failed: missing"):
                    self.verify_cpu_dispatch(scene)
        for marker in ("[PANIC] raw-only contradiction", "[USER-FAULT] after readiness"):
            with self.subTest(forbidden=marker):
                path.write_text(original + marker + "\n")
                with self.assertRaisesRegex(ValueError, "raw CPU marker contract failed:.*forbidden"):
                    self.verify_cpu_dispatch(scene)

    def test_cpu_dispatch_rejects_ambiguous_and_nonfinite_records(self):
        scene = self.record_cpu_dispatch()
        metadata = scene.boots[0].path / "metadata.json"
        serial = scene.boots[0].path / "qemu-serial.full.log"
        for path, before, after, issue in (
                (metadata, '"launch_to_ready_wall_ms": 12', '"launch_to_ready_wall_ms": 1e309', "nonfinite"),
                (metadata, '"clock":', '"clock": {}, "clock":', "duplicate"),
                (serial, '"pit": 101', '"pit": NaN', "nonfinite"),
                (serial, '"pit": 101', '"pit": 100, "pit": 101', "duplicate"),
                (scene.reports[0], '"elapsed_ns": 1200', '"elapsed_ns": true, "elapsed_ns": 1200', "duplicate"),
                (scene.reports[1], '"speedup": 1.0', '"speedup": Infinity', "nonfinite"),
        ):
            with self.subTest(path=path.name, issue=issue):
                original = path.read_text()
                self.assertIn(before, original)
                path.write_text(original.replace(before, after, 1))
                with self.assertRaisesRegex(ValueError, f"{issue} .*CPU evidence"):
                    self.verify_cpu_dispatch(scene)
                path.write_text(original)

    def test_cpu_dispatch_rejects_malformed_or_missing_idle_metadata(self):
        scene = self.record_cpu_dispatch()
        path = scene.boots[0].path / "metadata.json"
        original = path.read_text()
        for field, mode in (("runtime_ns", "negative runtime"), ("wall_ns", "missing wall clock")):
            with self.subTest(mode=mode):
                data = json.loads(original)
                idle = data["measurements"]["idle_vcpus"]
                if field == "runtime_ns":
                    idle["vcpus"][0][field] = -1
                else:
                    del idle[field]
                path.write_text(json.dumps(data))
                with self.assertRaisesRegex(ValueError, "invalid raw CPU evidence"):
                    self.verify_cpu_dispatch(scene)

    def test_cpu_dispatch_correctness_replay_does_not_expand_partial_kvm_or_tcg_scope(self):
        self.args.topologies = (1, 2)
        scene = self.record_cpu_dispatch()
        result = self.verify_cpu_dispatch(scene)
        self.assertEqual(result["numeric_gates"]["status"], "unavailable")
        self.assertEqual(result["metrics"]["2"]["speedup"], 2)
        self.args.accel = "tcg"
        result = self.verify_cpu_dispatch(self.record_cpu_dispatch())
        self.assertIsNone(result["numeric_gates"])
        self.assertNotIn("speedup", result["metrics"]["2"])

    @staticmethod
    def deadline_serial(archived, mode):
        # Synthetic serial envelope, using retained xAPIC trial values, not original serial.
        firmware = archived["firmware"]
        clock = archived["clock"]
        source = clock["guest_source"]
        cpus = archived["topology"]["emulator_vcpus"]
        canonical_clock = (f"[CLOCK] source={source} resolution_ns={clock['guest_resolution_ns']} "
                           f"event={clock['guest_timer_event']}")
        suite = deadline_manifest(firmware, source, cpus, mode)
        lines = [canonical_clock if marker.startswith("[CLOCK] ") else marker
                 for marker in suite["required"] if marker not in (
                     "[DEADLINE] all waits delivered and workers joined", DEADLINE_EXIT)]
        lines += ["[SMP] " + " ".join(f"{key}={cpu[key]}" for key in CPU_FIELDS)
                  for cpu in archived["boot_cpu_rows"]]
        lines += [DEADLINE_STDOUT + json.dumps(row) for row in archived["trials"]]
        lines += [reference.DEADLINE_DONE, DEADLINE_EXIT, "[PROCESS-RUN] VFS handles clean"]
        return "\n".join(lines) + "\n"

    def record_deadline_dispatch(self, mode="xapic"):
        image = self.output / "deadline-fixture.iso"
        image.write_bytes(b"synthetic pinned deadline image")
        self.args.terminal_iso = image
        self.args.scene = [f"deadline-{mode}"]
        scene, = reference.make_plan(self.args)
        archive = reference.ROOT / "docs/performance/op2-kvm-2026-12-07.json"
        cases = json.loads(archive.read_text())["cases"]
        results = {}
        for boot in scene.boots:
            case = cases[boot.group.removesuffix(f"-{mode}")]
            metadata = self.metadata(scene, boot, image)
            metadata["clock"] = case["clock"]
            self.record_boot(boot, metadata)
            serial = self.deadline_serial(case, mode)
            (boot.path / "qemu-serial.full.log").write_text(serial)
            result = verify_deadline(serial, metadata, metadata["clock"]["guest_source"], boot.cpus, mode)
            results[boot.group] = {"metadata": metadata, **result}
        scene.reports[0].write_text(json.dumps(results))
        return scene

    def verify_deadline_dispatch(self, scene):
        pinned = {scene.iso: reference.artifact(scene.iso, self.output)}
        evidence, _ = reference.verify_scene(scene, self.args, {}, None, pinned)
        return evidence

    def test_deadline_integrated_replays_both_apic_modes_without_numeric_gate(self):
        # Exercise the actual CLI planning entry point without launching wrappers.
        with contextlib.redirect_stdout(StringIO()) as stdout:
            self.assertEqual(reference.main([
                "--output", str(self.output), "--host-cpus", "0,1,2,3", "--plan",
                "--terminal-iso", str(self.output / "input.iso"),
                "--scene", "deadline-xapic", "--scene", "deadline-x2apic",
            ]), 0)
        plan = json.loads(stdout.getvalue())
        self.assertEqual([(row["name"], row["cold_boots"]) for row in plan],
                         [("deadline-xapic", 8), ("deadline-x2apic", 8)])
        for mode, name in APIC_MODES.items():
            with self.subTest(mode=mode):
                scene = self.record_deadline_dispatch(mode)
                self.assertEqual(len(scene.boots), 8)
                result = self.verify_deadline_dispatch(scene)
                self.assertIsNone(result["numeric_gates"])
                self.assertEqual(list(result["metrics"]), [boot.group for boot in scene.boots])
                case = result["metrics"][f"bios-hpet-1cpu-{mode}"]
                self.assertEqual(case["apic_mode"], name)
                self.assertEqual(case["waits_delivered"], 193)
                self.assertEqual(case["idle"], {"pit": 102, "lapic": [0]})
                quiet = case["scenes"]["quiet"]
                self.assertEqual((quiet["trials"], quiet["samples"], quiet["p95_ns"], quiet["max_ns"]),
                                 (5, 80, 7_256_560, 7_324_900))
                self.assertEqual(len(result["metrics"][f"uefi-pit-4cpu-{mode}"]["scenes"]["loaded"]["lapic"]), 4)

        scene = self.record_deadline_dispatch()
        original_boots = scene.boots[:]
        for boots in (original_boots[1:], original_boots + original_boots[:1], original_boots[::-1]):
            with self.subTest(boots=len(boots)):
                scene.boots = boots
                with self.assertRaisesRegex(ValueError, "out-of-order deadline boots"):
                    self.verify_deadline_dispatch(scene)
        scene.boots = original_boots

        path = scene.reports[0]
        text = path.read_text()
        for mutation, error in (
            (lambda data: data.pop(next(iter(data))), "stored deadline cases"),
            (lambda data: data.update(extra=next(iter(data.values()))), "stored deadline cases"),
            (lambda data: data.update({next(iter(data)): data.pop(next(iter(data)))}), "stored deadline cases"),
            (lambda data: next(iter(data.values()))["trials"][0].update(pit=1), "does not match"),
            (lambda data: next(iter(data.values())).update(pit_irq0_masked=0), "does not match"),
            (lambda data: next(iter(data.values()))["metadata"]["image"].update(bytes=float(scene.iso.stat().st_size)),
             "does not match"),
        ):
            with self.subTest(error=error):
                data = json.loads(text)
                mutation(data)
                path.write_text(json.dumps(data))
                with self.assertRaisesRegex(ValueError, error):
                    self.verify_deadline_dispatch(scene)
        path.write_text(text[:-1] + ", " + text[1:])
        with self.assertRaisesRegex(ValueError, "duplicate key"):
            self.verify_deadline_dispatch(scene)

    def test_deadline_integrated_rejects_late_early_or_duplicate_completion(self):
        scene = self.record_deadline_dispatch("x2apic")
        path = scene.boots[0].path / "qemu-serial.full.log"
        text = path.read_text()
        done = reference.DEADLINE_DONE + "\n"
        exit_line = DEADLINE_EXIT + "\n"
        idle = DEADLINE_STDOUT + "idle wait delivered\n"
        first_trial = next(line for line in text.splitlines(keepends=True)
                           if line.startswith(DEADLINE_STDOUT + "{"))
        last_trial = next(line for line in reversed(text.splitlines(keepends=True))
                          if line.startswith(DEADLINE_STDOUT + "{"))
        for forged, error in (
            (text.replace(done, ""), "missing="),
            (text.replace(done + exit_line, exit_line + done), "one deadline completion"),
            (text.replace(done, "").replace(first_trial, done + first_trial), "one deadline completion"),
            (text.replace(last_trial + done, done + last_trial), "one deadline completion"),
            (text.replace(done, done + done), "one deadline completion"),
            (text.replace(done, done.rstrip() + " extra\n"), "invalid raw deadline evidence"),
            (text + idle, "one deadline completion"),
            (text + first_trial, "record after exit"),
            (text.replace("[PROCESS-RUN] VFS handles clean\n", ""), "cleanup"),
        ):
            with self.subTest(error=error):
                self.assertNotEqual(text, forged)
                path.write_text(forged)
                with self.assertRaisesRegex(ValueError, error):
                    self.verify_deadline_dispatch(scene)

        ready = DEADLINE_READY + "\n"
        for forged in (
            text.replace(ready, "") + ready,
            text.replace(ready, "").replace(done, ready + done),
            text.replace(ready, "").replace(first_trial, first_trial + "[USER-FAULT]\n") + ready,
            text.replace(ready, ready + ready),
            text.replace(ready, "[STDOUT] " + ready),
        ):
            with self.subTest(readiness=forged.find(DEADLINE_READY)):
                self.assertNotEqual(text, forged)
                path.write_text(forged)
                with self.assertRaisesRegex(ValueError, "terminal readiness"):
                    self.verify_deadline_dispatch(scene)

        # The boot self-tests may fault before terminal readiness, but thereafter
        # the same marker is forbidden. Support the actual prompt-prefixed row.
        path.write_text(text.replace(ready, "[USER-FAULT]\nroot@dunit:~# " + ready))
        self.assertIsNone(self.verify_deadline_dispatch(scene)["numeric_gates"])

    def test_deadline_integrated_requires_exact_raw_clock_and_bracketed_cpu_rows(self):
        scene = self.record_deadline_dispatch()
        path = scene.boots[0].path / "qemu-serial.full.log"
        text = path.read_text()
        clock = "[CLOCK] source=hpet resolution_ns=10 event=pit-100hz"
        bracket = "[CLOCK-SMP] bracketed_cpus=1"
        firmware = "[BOOT] firmware=BIOS"
        apic = "[SMP] apic_mode=xapic-mmio"
        for old, new, error in (
            (clock, clock.replace("ns=10", "ns=10000000"), r"exact \[CLOCK\]"),
            (clock, clock.replace("pit-100hz", "hpet"), r"exact \[CLOCK\]"),
            (clock, clock + "\n" + clock, r"exact \[CLOCK\]"),
            (clock, clock + "\n[CLOCK] source=pit resolution_ns=10000000 event=pit-100hz", r"exact \[CLOCK\]"),
            (bracket, bracket + "0", r"exact \[CLOCK-SMP\]"),
            (bracket, bracket + "\n" + bracket, r"exact \[CLOCK-SMP\]"),
            (bracket, bracket + "\n[CLOCK-SMP] bracketed_cpus=4", r"exact \[CLOCK-SMP\]"),
            (firmware, "[BOOT] firmware=UEFI", "marker contract"),
            (firmware, firmware + "\n[BOOT] firmware=UEFI", "exact.*firmware"),
            (apic, "[SMP] apic_mode=x2apic-msr", "APIC mode"),
            (reference.DEADLINE_DONE, "[USER-FAULT]\n" + reference.DEADLINE_DONE, "forbidden="),
        ):
            with self.subTest(new=new):
                self.assertIn(old, text)
                path.write_text(text.replace(old, new))
                with self.assertRaisesRegex(ValueError, error):
                    self.verify_deadline_dispatch(scene)

    def test_deadline_integrated_requires_integer_requested_vcpus_even_when_reports_agree(self):
        scene = self.record_deadline_dispatch()
        boot = scene.boots[0]
        path = boot.path / "metadata.json"
        stored = json.loads(scene.reports[0].read_text())
        metadata = stored[boot.group]["metadata"]
        for replacement in (True, 1.0):
            with self.subTest(replacement=replacement):
                metadata["guest"]["requested_vcpus"] = replacement
                path.write_text(json.dumps(metadata))
                scene.reports[0].write_text(json.dumps(stored))
                with self.assertRaisesRegex(ValueError, "requested_vcpus must be an integer"):
                    self.verify_deadline_dispatch(scene)

    @staticmethod
    def ipc_archive():
        path = Path(__file__).resolve().parents[1] / "docs/performance/op8-contention-kvm-2026-12-07.json"
        return json.loads(path.read_text())["ipc"]

    @staticmethod
    def ipc_serial(case, profiled, archived):
        # Synthetic serial envelope, using real retained parsed trial shapes, not historical raw logs.
        suite = ipc_contract(*CASES[case], profiled)
        done = next(line for line in suite["required"] if line.startswith("[IPC-GROUP] mode="))
        lines = [line for line in suite["required"] if line not in (IPC_EXIT, "[IO-PROFILE]", done)]
        lines.append(IPC_LOADED)
        clients = archived["clients"]

        def rss_line(row):
            return (f"[USER-RSS] pid={row['pid']} owned={row['owned_pages']} borrowed={row['borrowed_pages']} "
                    f"inaccessible={row['inaccessible_pages']} page_tables={row['page_table_pages']} "
                    f"pmm_free_bytes={row['pmm_free_bytes']}")

        seen = set()
        for row in archived["rss"]:
            if row["pid"] not in seen:
                lines.append(rss_line(row))
                seen.add(row["pid"])
        for trial, elapsed in enumerate(archived["group_ns"]):
            for i, lane, pid, ns, checksum in archived["lane_rows"][trial * clients:(trial + 1) * clients]:
                lines.append(f"[STDOUT] [IPC-LANE] trial={i} lane={lane} pid={pid} ns={ns} checksum={checksum}")
            lines.append(f"[STDOUT] [IPC-GROUP] trial={trial} ns={elapsed}")
        keys = ("attempts", "samples", "contended", "wait", "wait_max", "elapsed", "elapsed_max",
                "irq_count", "irq_max_ns")
        for row in archived["profiles"]:
            fields = " ".join(f"{key}={row[key]}" for key in keys)
            lines.append(f"[IO-PROFILE] cpu={row['cpu']} scope={row['scope']} unit={row['unit']} {fields}")
        for row in archived["rss"]:
            if row["pid"] in seen:
                seen.remove(row["pid"])
            else:
                lines.append(rss_line(row))
        lines.extend(("[STDOUT] " + done, IPC_EXIT, "[PROCESS-RUN] VFS handles clean"))
        return "\n".join(lines) + "\n"

    def record_ipc_dispatch(self):
        image = self.output / "ipc-fixture.iso"
        image.write_bytes(b"synthetic pinned IPC image")
        scene = self.scene("ipc-contention", image)
        scene.report("results.json")
        measured = self.ipc_archive()["candidate"]
        results = {}
        for case, (_, _, _, cpus) in CASES.items():
            for profiled in (False, True):
                name = ipc_boot_name(case, profiled)
                scene.boot(name, cpus)
                boot = scene.boots[-1]
                meta = self.metadata(scene, boot, image)
                self.record_boot(boot, meta)
                serial = self.ipc_serial(case, profiled, measured[name])
                (boot.path / "qemu-serial.full.log").write_text(serial)
                results[name] = ipc_boot_result(serial, meta, case, profiled)
        scene.reports[0].write_text(json.dumps(results))
        return scene

    def verify_ipc_dispatch(self, scene):
        pinned = {scene.iso: reference.artifact(scene.iso, self.output)}
        result, _ = reference.verify_scene(scene, self.args, {}, None, pinned)
        return result

    def test_ipc_replays_archived_aggregate_shapes_not_original_serial(self):
        count = 0
        for cohort in self.ipc_archive().values():
            for name, row in cohort.items():
                case, suffix = name.rsplit('-', 1)
                profiled = suffix == 'profiled'
                meta = {"guest": row["cpus"], "clock": {"guest_source": "hpet"},
                        "result": {"ok": True, "missing": [], "forbidden": []}}
                parsed = ipc_boot_result(self.ipc_serial(case, profiled, row), meta, case, profiled)
                for key in ("group_ns", "lane_rows", "rss", "profiles"):
                    self.assertEqual(json.loads(json.dumps(parsed[key])), row[key])
                self.assertEqual(parsed["median_group_ns"], sorted(row["group_ns"][1:])[2])
                count += 1
        self.assertEqual(count, 24)

    def test_ipc_integrated_replays_all_planned_boots_without_timing_gate(self):
        scene = self.record_ipc_dispatch()
        result = self.verify_ipc_dispatch(scene)
        self.assertIsNone(result["numeric_gates"])
        self.assertEqual(len(result["metrics"]), 10)
        self.assertEqual(result["metrics"]["shared-smp-profiled"]["bytes"], 64 * 1024)
        self.assertEqual(result["metrics"]["shared-smp-profiled"]["measured_trials"], 5)
        self.assertEqual(result["metrics"]["inline-up-plain"]["clients"], 3)

    def test_ipc_integrated_rejects_empty_extra_or_forged_stored_results(self):
        scene = self.record_ipc_dispatch()
        path = scene.reports[0]
        original = path.read_text()
        for label in ("empty", "extra", "lane checksum", "different JSON type", "distinct boot metadata"):
            with self.subTest(label=label):
                result = json.loads(original)
                row = result["inline-up-plain"]
                if label == "empty":
                    result.clear()
                elif label == "extra":
                    result["extra-boot"] = row
                elif label == "lane checksum":
                    row["lane_rows"][0][-1] += 1
                elif label == "different JSON type":
                    row["clients"] = 3.0
                else:
                    row["metadata"]["measurements"]["launch_to_ready_wall_ms"] += 1
                path.write_text(json.dumps(result))
                with self.assertRaisesRegex(ValueError, "stored IPC results.json does not match replay"):
                    self.verify_ipc_dispatch(scene)
        path.write_text(original.replace('"inline-up-plain":', '"inline-up-plain": {}, "inline-up-plain":', 1))
        with self.assertRaisesRegex(ValueError, "duplicate key in IPC evidence"):
            self.verify_ipc_dispatch(scene)

    def test_ipc_integrated_rejects_missing_or_contradictory_raw_marker_contract(self):
        scene = self.record_ipc_dispatch()
        path = scene.boots[0].path / "qemu-serial.full.log"
        raw = path.read_text()
        for changed in ("", raw + "[PANIC] raw-only contradiction\n",
                        raw + "[IO-PROFILE] plain must not be profiled\n",
                        raw.replace("[CLOCK] source=hpet", "")):
            with self.subTest(changed=changed[-64:]):
                path.write_text(changed)
                with self.assertRaisesRegex(ValueError, "raw IPC marker contract failed"):
                    self.verify_ipc_dispatch(scene)
        path.write_text("[USER-FAULT] deliberately earlier than readiness\n" + raw)
        self.assertEqual(len(self.verify_ipc_dispatch(scene)["metrics"]), 10)

    def test_ipc_integrated_rejects_raw_order_workers_and_retirement(self):
        scene = self.record_ipc_dispatch()
        path = scene.boots[0].path / "qemu-serial.full.log"
        raw = path.read_text()
        lane = next(line for line in raw.splitlines() if "[IPC-LANE] " in line)
        rss = next(line for line in raw.splitlines() if "[USER-RSS] " in line)
        group = next(line for line in raw.splitlines() if "[IPC-GROUP] trial=" in line)
        terminal = next(line for line in raw.splitlines() if " all checks passed" in line)
        checksum = lane.split(" checksum=")[1]
        for patched, hint in (
                (raw.replace(lane + "\n", "", 1), "client time samples"),
                (raw.replace(lane, lane + "\n" + lane, 1), "client time samples"),
                (raw.replace(lane, lane.replace(checksum, "0"), 1), "client work or time"),
                (raw.replace(rss + "\n", "", 1), "RSS snapshots"),
                (raw.replace(group + "\n", "", 1).replace(lane, group + "\n" + lane, 1),
                 "out-of-order IPC group, client"),
                (raw.replace(terminal + "\n", "").replace(lane, terminal + "\n" + lane, 1),
                 "after workload completion"),
                (raw.replace("[PROCESS-RUN] VFS handles clean", ""), "missing or ambiguous VFS cleanup"),
                (raw + lane + "\n", "outside the measured exec"),
        ):
            with self.subTest(hint=hint):
                path.write_text(patched)
                with self.assertRaisesRegex(ValueError, hint):
                    self.verify_ipc_dispatch(scene)

    def test_ipc_integrated_rejects_spoofed_or_unrelated_kernel_lifecycle(self):
        scene = self.record_ipc_dispatch()
        path = scene.boots[0].path / "qemu-serial.full.log"
        raw = path.read_text()
        clean = "[PROCESS-RUN] VFS handles clean"
        for changed, expected in (
                (raw.replace(IPC_EXIT, "[STDOUT] " + IPC_EXIT).replace(clean, "[STDOUT] " + clean),
                 "kernel IPC evidence appeared in the user stdout"),
                (raw.replace(clean, "[EXEC] /app/other returned code=0\n" + clean),
                 "unexpected IPC exec scope"),
                (raw.replace(clean, clean + "\n" + clean), "ambiguous VFS cleanup"),
        ):
            with self.subTest(expected=expected):
                path.write_text(changed)
                with self.assertRaisesRegex(ValueError, expected):
                    self.verify_ipc_dispatch(scene)

    def test_ipc_integrated_rejects_misplaced_rss_and_profile_phases(self):
        scene = self.record_ipc_dispatch()
        path = scene.boots[1].path / "qemu-serial.full.log"
        original = path.read_text()
        for prefix in ("[USER-RSS]", "[IO-PROFILE]"):
            with self.subTest(prefix=prefix):
                lines = original.splitlines()
                misplaced = [line for line in lines if line.startswith(prefix)]
                filtered = [line for line in lines if not line.startswith(prefix)]
                trial = next(i for i, line in enumerate(filtered) if "[IPC-GROUP] trial=1 " in line)
                path.write_text("\n".join(filtered[:trial] + misplaced + filtered[trial:]) + "\n")
                with self.assertRaisesRegex(ValueError, "out-of-order IPC group, client, RSS or profile"):
                    self.verify_ipc_dispatch(scene)

    def test_ipc_integrated_rejects_ambiguous_raw_profile(self):
        scene = self.record_ipc_dispatch()
        path = scene.boots[1].path / "qemu-serial.full.log"
        raw = path.read_text()
        line = next(line for line in raw.splitlines() if "[IO-PROFILE] " in line)
        for patched, hint in ((line + " irq_count=0", "duplicate field"),
                              (line + "\n[IO-PROFILE] broken", "malformed raw IPC profile")):
            with self.subTest(hint=hint):
                path.write_text(raw.replace(line, patched, 1))
                with self.assertRaisesRegex(ValueError, hint):
                    self.verify_ipc_dispatch(scene)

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

    @staticmethod
    def drag_ppm(path, resolution, displaced):
        width, height = resolution
        header = f"P6\n{width} {height}\n255\n".encode()
        left, top, right, bottom = DRAG_PATCH
        pixels = bytes((255, 0, 0, 0, 255, 0, 0, 0, 255, 85, 68, 51)) * ((right - left) // 4)
        with path.open("wb") as file:
            file.write(header)
            file.truncate(len(header) + 3 * width * height)
            for y in range(top, bottom):
                file.seek(len(header) + 3 * (y * width + left + displaced))
                file.write(pixels)

    @staticmethod
    def drag_serial(folder, resolution, work_ns):
        lines = [marker for marker in drag_contract(folder, resolution)["required"]
                 if not marker.startswith("[PERF-CADENCE]")]
        for seq in range(3):
            active = seq == 2
            duration = work_ns if active else 1_000_000
            work, gaps = [0] * BINS, [0] * BINS
            work[min((duration + 999_999) // 1_000_000, BINS - 1)] = 128
            gaps[16] = 64 if active else 0
            lines.append(f"[PERF-SERVER] seq={seq} frames=128 pointer={128 if active else 0} "
                         "present_pixels=0 lost=0 clock_failures=0")
            lines.append(f"[PERF-CADENCE] seq={seq} frames=128 presented={65 if active else 0} "
                         f"work_late={128 if duration > 16_000_000 else 0} gaps_over_two_periods=0 "
                         f"work_max_ns={duration} gap_max_ns={16_000_000 if active else 0} "
                         f"work_bins={','.join(map(str, work))} gap_bins={','.join(map(str, gaps))}")
        return "\n".join(lines) + "\n"

    def record_drag(self, *, name="dwm-1080", durations=(16_000_000,)):
        image = self.output / "dwm-fixture.iso"
        image.write_bytes(b"synthetic pinned DWM image")
        scene = self.scene(name, image, "dwm")
        resolution = RESOLUTIONS["1920x1080" if name == "dwm-1080" else "2560x1440"]
        runs = []
        for index, work_ns in enumerate(durations, 1):
            folder = f"boot-{index:02}"
            scene.boot(folder, 4, pins=self.args.pin_vcpus)
            scene.report(f"{folder}/result.json", f"{folder}/before-drag.ppm", f"{folder}/after-drag.ppm")
            boot = scene.boots[-1]
            metadata = self.metadata(scene, boot, image)
            self.record_boot(boot, metadata)
            (boot.path / "qemu-serial.full.log").write_text(self.drag_serial(boot.path, resolution, work_ns))
            (boot.path / "run.log").write_text('[INPUT-TIMING] {"phase":"window-drag","wall_ns":9200000000}\n')
            self.drag_ppm(boot.path / "before-drag.ppm", resolution, 0)
            self.drag_ppm(boot.path / "after-drag.ppm", resolution, DRAG_OFFSET_X)
            row = drag_result(boot.path, resolution, metadata)
            row["verified_image_profile"] = "dwm"
            (boot.path / "result.json").write_text(json.dumps(row))
            runs.append(row)
        scene.report("series.json")
        (scene.folder / "series.json").write_text(json.dumps(runs))
        return scene

    def test_dwm_p95_gate_checks_each_boot_and_bounds_raw_overflow_bucket(self):
        scene = self.record_drag(name="dwm-1440", durations=(20_000_000, 70_100_000))
        self.args.max_work_p95_ms = 21
        self.args.max_long_gap_percent = 2
        metrics = reference.scene_metrics(scene)
        self.assertEqual(metrics["work_p95_upper_ms"]["per_boot"], [20, 71])
        self.assertEqual(reference.gates(scene, self.args, {}, metrics)["status"], "fail")

    def test_dwm_reference_rejects_replaced_passing_rates_and_typed_fields(self):
        scene = self.record_drag(durations=(17_000_001,))
        self.args.max_late_work_percent = 40
        self.args.max_long_gap_percent = 15
        pinned = {scene.iso: reference.artifact(scene.iso, self.output)}
        chosen, _ = reference.verify_scene(scene, self.args, {}, None, pinned)
        self.assertEqual(chosen["numeric_gates"]["status"], "fail")
        path = scene.boots[0].path / "result.json"
        original = path.read_text()
        for field in ("rate", "type"):
            with self.subTest(field=field):
                stored = json.loads(original)
                if field == "rate":
                    stored["drag"]["late_work_percent"] = 0.0
                else:
                    stored["drag"]["work"]["samples"] = 128.0
                path.write_text(json.dumps(stored))
                (scene.folder / "series.json").write_text(json.dumps([stored]))
                with self.assertRaisesRegex(ValueError, "stored drag evidence does not match replay"):
                    reference.verify_scene(scene, self.args, {}, None, pinned)

    def test_dwm_reference_rejects_bad_series_or_duplicate_keys(self):
        scene = self.record_drag()
        path = scene.folder / "series.json"
        original = path.read_text()
        self.args.max_late_work_percent = 40
        self.args.max_long_gap_percent = 15
        self.assertEqual(reference.gates(scene, self.args, {}, reference.scene_metrics(scene))["status"], "pass")
        path.write_text('[]')
        with self.assertRaisesRegex(ValueError, "stored drag evidence does not match replay"):
            reference.scene_metrics(scene)
        path.write_text(original.replace('"resolution":', '"resolution": null, "resolution":', 1))
        with self.assertRaisesRegex(ValueError, "duplicate key in drag evidence"):
            reference.scene_metrics(scene)

    def test_dwm_reference_rejects_malformed_or_unmoved_capture_with_intact_json(self):
        scene = self.record_drag()
        before = scene.boots[0].path / "before-drag.ppm"
        after = scene.boots[0].path / "after-drag.ppm"
        after.write_text("incorrect nonempty file")
        with self.assertRaisesRegex(ValueError, "expected 1920x1080 QEMU capture"):
            reference.scene_metrics(scene)
        after.write_bytes(before.read_bytes())
        with self.assertRaisesRegex(ValueError, "did not move by the expected 288 pixels"):
            reference.scene_metrics(scene)

    def test_dwm_reference_rejects_raw_panic_missing_backend_and_bad_input_timing(self):
        scene = self.record_drag()
        serial = scene.boots[0].path / "qemu-serial.full.log"
        run_log = scene.boots[0].path / "run.log"
        original = serial.read_text()
        for changed in (original + "[PANIC] raw-only contradiction\n",
                        original.replace("[DISPLAY] backend: bochs-vbe", "")):
            serial.write_text(changed)
            with self.assertRaisesRegex(ValueError, "raw drag marker contract failed"):
                reference.scene_metrics(scene)
        serial.write_text(original)
        for raw in ('[INPUT-TIMING] {"phase":"window-drag","wall_ns":true}\n',
                    '[INPUT-TIMING] {"phase":"window-drag","wall_ns":1,"wall_ns":2}\n'):
            run_log.write_text(raw)
            with self.assertRaisesRegex(ValueError, "drag input timing|duplicate key in drag evidence"):
                reference.scene_metrics(scene)

    def test_dwm_reference_rejects_impossibly_short_aligned_input_duration(self):
        scene = self.record_drag()
        boot = scene.boots[0]
        (boot.path / "run.log").write_text('[INPUT-TIMING] {"phase":"window-drag","wall_ns":1}\n')
        result = reference.load_json(boot.path / "result.json")
        result["drag_input_wall_ns"] = 1
        (boot.path / "result.json").write_text(json.dumps(result))
        (scene.folder / "series.json").write_text(json.dumps([result]))
        with self.assertRaisesRegex(ValueError, "drag input timing is shorter than its scheduled motion"):
            reference.scene_metrics(scene)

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
